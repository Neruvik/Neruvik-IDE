//! The result card: the rows read so far, how to read more, export them or stop.

use super::csv::{Export, Fate};
use super::driver::Row;
use super::worker::Command;
use super::{MAX_ROWS, Notice, PAGE_ROWS, Pending, Table, TableName, Wait, grid, notify};
use crate::App;
use crate::badge::{Badge, Tone};
use crate::button::ActionButton;
use crate::chrome::text_cell;
use crate::empty_state::EmptyState;
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::{control, message, pal, text};
use crate::ui::menu_icons::MenuIcon;
use egui::{Context, FontId, Rect, RichText, Sense, Ui, UiBuilder, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// Loaded rows written between two checks for a cancel request.
const EXPORT_CHUNK: usize = 1000;

/// The line below the rows, and the search above them.
const FOOT: f32 = 28.0;
const SEARCH: f32 = 190.0;

/// Whether the rows of a result not read yet can still be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rest {
    /// Every row has been read.
    Complete,
    /// The server holds more rows, and the connection waits for a page request.
    Open,
    /// More rows were left unread and the result has been closed.
    Closed,
}

/// A query result shown in the dock.
pub struct Output {
    pub key: String,
    pub id: u64,
    pub table: Table,
    pub rest: Rest,
    /// The source and the first line of the query, set with the first page.
    pub summary: String,
    /// The table whose rows these are, when they were asked for from the tree.
    pub(super) from: Option<TableName>,
    pub(super) view: grid::View,
    /// A script can still change its schema when the remaining rows are read.
    pub(super) changes_schema: bool,
    elapsed: Duration,
    /// The outcome of the last action on the result, and whether it failed.
    note: Option<(String, bool)>,
}

impl Output {
    pub fn new(key: &str, id: u64, table: Table, rest: Rest, elapsed: Duration) -> Self {
        Self {
            key: key.to_owned(),
            id,
            table,
            rest,
            summary: String::new(),
            from: None,
            view: grid::View::default(),
            changes_schema: false,
            elapsed,
            note: None,
        }
    }

    /// The connection no longer holds the rest of the result.
    pub fn close(&mut self, note: Option<String>, failed: bool) {
        if self.rest == Rest::Open {
            self.rest = Rest::Closed;
        }
        self.note = note.map(|text| (text, failed));
    }

    fn status(&self) -> String {
        let rows = self.table.rows.len();
        let rows = crate::i18n::plural("database.rows", rows);
        let ms = self.elapsed.as_millis();
        match self.rest {
            Rest::Complete => t!("database.result.complete", rows = rows, ms = ms),
            Rest::Open => t!("database.result.open", rows = rows, ms = ms),
            Rest::Closed => t!("database.result.closed", rows = rows, ms = ms),
        }
        .into_owned()
    }
}

/// What a click in the result card asks for.
enum Action {
    More(usize),
    Export,
    Cancel,
}

impl App {
    /// The result in the dock.
    pub(crate) fn sql_view(&mut self, ui: &mut Ui) {
        let mut action = self.waiting_bar(ui);
        let busy = self.db.pending.is_some();
        // The types of the columns are known for a table of the tree.
        let table = match &self.db.result {
            Some(Ok(output)) => output.from.clone().map(|table| (output.key.clone(), table)),
            _ => None,
        };
        let fields = table.and_then(|(key, table)| {
            let fields = self.db.table_fields(&key, &table)?;
            Some(fields.to_vec())
        });
        match &mut self.db.result {
            None if busy => {}
            None => {
                EmptyState::new(MenuIcon::List, t!("database.sql.none"))
                    .about(t!("database.sql.empty"))
                    .show(ui);
            }
            Some(Err(error)) => {
                // A long server error scrolls inside the dock instead of being clipped.
                let room = (ui.available_height() - 2.0 * f32::from(message::ABOVE)).max(40.0);
                Message::error(&*error).code().highest(room).show(ui);
            }
            Some(Ok(output)) => {
                action = result_bar(ui, output, busy).or(action);
                if let Some((note, true)) = &output.note {
                    Message::error(note).show(ui);
                }
                if !output.table.columns.is_empty() {
                    let whole = ui.available_rect_before_wrap();
                    let (rows, foot) = whole.split_top_bottom_at_y(whole.bottom() - FOOT);
                    let builder = UiBuilder::new().max_rect(rows);
                    let mut inner = ui.new_child(builder);
                    let fields = fields.as_deref();
                    grid::show(&mut inner, &output.table, fields, &mut output.view, None);
                    foot_line(ui, foot, output);
                    ui.allocate_rect(whole, Sense::hover());
                }
            }
        }
        let ctx = ui.ctx().clone();
        match action {
            Some(Action::More(count)) => self.more_rows(count),
            Some(Action::Export) => self.export_result(&ctx),
            Some(Action::Cancel) => self.db.cancel(&ctx),
            None => {}
        }
    }

    /// How long the query has run, and the button that ends it.
    fn waiting_bar(&self, ui: &mut Ui) -> Option<Action> {
        let pending = self.db.pending.as_ref()?;
        let mut action = None;
        ui.horizontal(|ui| {
            ui.spinner();
            let waited = pending.started.elapsed().as_secs();
            let waited = t!("database.result.waiting", seconds = waited);
            ui.label(RichText::new(waited).color(pal().muted));
            let cancel = ActionButton::secondary(t!("database.result.cancel"))
                .toolbar()
                .enabled(self.db.cancellable());
            let cancel = ui.add(cancel);
            if cancel
                .on_hover_text(t!("database.result.cancel.tooltip"))
                .clicked()
            {
                action = Some(Action::Cancel);
            }
        });
        if let Some(note) = &pending.note {
            Message::error(note).show(ui);
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        action
    }

    pub(super) fn more_rows(&mut self, count: usize) {
        let Some(Ok(output)) = &self.db.result else {
            return;
        };
        let (key, id) = (output.key.clone(), output.id);
        self.send_for_result(key, id, Command::More { id, count }, Wait::Page);
    }

    /// Sends a request about the open result and waits for its answer.
    fn send_for_result(&mut self, key: String, id: u64, command: Command, wait: Wait) {
        let sent = self
            .db
            .links
            .get(&key)
            .is_some_and(|link| link.worker.commands.send(command).is_ok());
        if !sent {
            if let Some(Ok(output)) = &mut self.db.result {
                output.close(
                    Some(t!("database.result.connection_closed").into_owned()),
                    true,
                );
            }
            return;
        }
        self.db.pending = Some(Pending::new(key, id, wait));
    }

    /// Writes the rows read so far to a chosen file, and lets the worker add the rest.
    /// The file is written on a thread of its own, which the cancel button stops.
    fn export_result(&mut self, ctx: &Context) {
        let Some(Ok(output)) = &mut self.db.result else {
            return;
        };
        let mut dialog = rfd::FileDialog::new()
            .set_file_name(t!("database.result.file_name"))
            .add_filter("CSV", &["csv"]);
        if let Some(workspace) = &self.workspace {
            dialog = dialog.set_directory(workspace.root());
        }
        let Some(path) = dialog.save_file() else {
            return;
        };
        let (key, id) = (output.key.clone(), output.id);
        let worker = match output.rest {
            Rest::Open => {
                let Some(link) = self.db.links.get(&key) else {
                    output.close(
                        Some(t!("database.result.connection_closed").into_owned()),
                        true,
                    );
                    return;
                };
                Some(link.worker.commands.clone())
            }
            Rest::Complete | Rest::Closed => None,
        };
        let (columns, rows) = (output.table.columns.clone(), output.table.rows.clone());
        let stop = Arc::new(Fate::default());
        let mut pending = Pending::new(key.clone(), id, Wait::Export);
        pending.stop = Some(Arc::clone(&stop));
        self.db.pending = Some(pending);
        let (notices, ctx) = (self.db.notices.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            let job = ExportJob {
                path,
                id,
                worker,
                stop,
            };
            // `None`: the worker took the file and reports the end itself.
            if let Some(result) = job.write(&columns, &rows).transpose() {
                notify(&notices, &ctx, key, id, Notice::Exported(result));
            }
        });
    }
}

/// A CSV export of result `id` running away from the interface thread.
struct ExportJob {
    path: PathBuf,
    id: u64,
    /// The worker that adds the unread rows of an open result.
    worker: Option<Sender<Command>>,
    stop: Arc<Fate>,
}

impl ExportJob {
    /// Writes the loaded rows, then finishes the file, or hands it to the worker and
    /// gives `None`. An unfinished file is removed, leaving `path` as it was; when the
    /// worker never got it, its open result is closed, freeing the connection.
    fn write(self, columns: &[String], rows: &[Row]) -> Result<Option<(PathBuf, u64)>, String> {
        let result = self.write_rows(columns, rows);
        if result.is_err()
            && let Some(worker) = &self.worker
        {
            let _ = worker.send(Command::Stop);
        }
        result
    }

    fn write_rows(
        &self,
        columns: &[String],
        rows: &[Row],
    ) -> Result<Option<(PathBuf, u64)>, String> {
        let stopped = || {
            self.stop
                .cancelled()
                .then(|| t!("database.error.interrupted").into_owned())
        };
        let mut export = Export::create(&self.path, columns)?;
        for chunk in rows.chunks(EXPORT_CHUNK) {
            if let Some(error) = stopped() {
                return Err(error);
            }
            export.rows(chunk)?;
        }
        if let Some(error) = stopped() {
            return Err(error);
        }
        match &self.worker {
            Some(worker) => worker
                .send(Command::Export {
                    id: self.id,
                    export,
                    stop: Arc::clone(&self.stop),
                })
                .map(|()| None)
                .map_err(|_| t!("database.result.connection_closed").into_owned()),
            None => export
                .finish(&self.stop)
                .map(|count| Some((self.path.clone(), count))),
        }
    }
}

/// What was asked, how much came back, a search in it, and what can be done with it.
fn result_bar(ui: &mut Ui, output: &mut Output, busy: bool) -> Option<Action> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
        let summary = output.summary.trim();
        if !summary.is_empty() {
            let most = (ui.available_width() * 0.35).max(80.0);
            let title = crate::ui::parts::text(ui, summary, format, most);
            let size = vec2(title.size().x, control::TOOLBAR);
            let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Label, true, summary.to_owned())
            });
            crate::ui::parts::paint_text(ui, &title, rect.left(), rect.center().y);
            if title.elided {
                response.on_hover_text(summary);
            }
        }
        if output.table.columns.is_empty() {
            let done = Badge::new(t!("database.sql.done"), Tone::Success);
            ui.add(done);
            return;
        }
        let tone = match output.rest {
            Rest::Complete => Tone::Success,
            Rest::Open => Tone::Accent,
            Rest::Closed => Tone::Neutral,
        };
        ui.add(Badge::new(output.status(), tone));
        let filter = TextField::search(&mut output.view.filter)
            .hint(t!("database.result.filter"))
            .toolbar()
            .width(SEARCH);
        ui.add(filter);
        action = result_buttons(ui, output, busy);
    });
    if output.rest == Rest::Open && output.table.rows.len() >= MAX_ROWS {
        let limit = t!("database.result.limit", max = MAX_ROWS);
        Message::warning(limit).show(ui);
    }
    ui.add_space(4.0);
    action
}

/// Reading more rows and exporting.
fn result_buttons(ui: &mut Ui, output: &Output, busy: bool) -> Option<Action> {
    let mut action = None;
    let loaded = output.table.rows.len();
    let room = MAX_ROWS.saturating_sub(loaded);
    let button = |label, enabled| ActionButton::secondary(label).toolbar().enabled(enabled);
    if output.rest == Rest::Open {
        let next = PAGE_ROWS.min(room);
        let more = t!("database.result.more", count = next);
        if ui.add(button(more, !busy && next > 0)).clicked() {
            action = Some(Action::More(next));
        }
        let all = ui.add(button(t!("database.result.all"), !busy && room > 0));
        let hint = t!("database.result.all.tooltip", max = MAX_ROWS);
        if all.on_hover_text(hint).clicked() {
            action = Some(Action::More(room));
        }
    }
    let (label, hint) = match output.rest {
        Rest::Closed => (
            t!("database.result.export_loaded", count = loaded),
            t!("database.result.export_loaded.tooltip"),
        ),
        Rest::Open => (
            t!("database.result.export_all"),
            t!("database.result.export_all.tooltip"),
        ),
        Rest::Complete => (
            t!("database.result.export"),
            t!("database.result.export.tooltip"),
        ),
    };
    if ui.add(button(label, !busy)).on_hover_text(hint).clicked() {
        action = Some(Action::Export);
    }
    action
}

/// Whether these are all the rows, and the keys of the rows.
fn foot_line(ui: &Ui, rect: Rect, output: &Output) {
    let line = egui::Stroke::new(1.0_f32, pal().line);
    ui.painter().hline(rect.x_range(), rect.top(), line);
    let small = || FontId::proportional(text::SMALL);
    let copy = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::C);
    let keys = t!(
        "database.result.keys",
        keys = ui.ctx().format_shortcut(&copy)
    );
    let keys = ui
        .painter()
        .layout_no_wrap(keys.into_owned(), small(), pal().muted);
    let loaded = output.table.rows.len();
    let state = match (&output.note, output.rest) {
        (Some((note, false)), _) => note.clone(),
        _ if output.view.shown() < loaded => {
            let shown = output.view.shown();
            t!("database.result.filtered", shown = shown, all = loaded).into_owned()
        }
        (_, Rest::Complete) => t!("database.result.whole").into_owned(),
        (_, Rest::Open | Rest::Closed) => t!("database.result.part").into_owned(),
    };
    let fits = rect.width() > keys.size().x + 260.0;
    let end = if fits {
        let left = rect.right() - keys.size().x - 4.0;
        let top = rect.center().y - keys.size().y / 2.0;
        ui.painter()
            .galley(egui::pos2(left, top), keys, pal().muted);
        left - 12.0
    } else {
        rect.right()
    };
    let left = rect.left() + 4.0;
    let name = state.clone();
    text_cell(ui, rect, (left, end - left), (&state, small(), pal().muted));
    let place = Rect::from_min_size(rect.min, vec2(end - left, rect.height()));
    let response = ui.interact(place, ui.unique_id().with("result-state"), Sense::hover());
    let info = || egui::WidgetInfo::labeled(egui::Role::Label, true, &name);
    response.widget_info(info);
    response.on_hover_text(&state);
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::super::driver::Connection;
    use super::super::sqlite::Sqlite;
    use super::super::worker;
    use super::*;
    use std::sync::mpsc;

    fn loaded() -> (Vec<String>, Vec<Row>) {
        let rows = (1..=2500).map(|i| vec![Some(i.to_string())]).collect();
        (vec!["i".to_owned()], rows)
    }

    fn job(path: PathBuf, worker: Option<Sender<Command>>, stopped: bool) -> ExportJob {
        let stop = Arc::new(Fate::default());
        if stopped {
            stop.cancel();
        }
        ExportJob {
            path,
            id: 7,
            worker,
            stop,
        }
    }

    /// PR #45 review: the local phase of an export, without the worker.
    #[test]
    fn a_complete_result_is_written_and_put_in_place() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("all.csv");
        let (columns, rows) = loaded();
        let done = job(path.clone(), None, false).write(&columns, &rows);
        assert_eq!(done, Ok(Some((path.clone(), 2500))));
        let text = std::fs::read_to_string(&path).expect("file");
        assert!(text.starts_with("i\r\n1\r\n2\r\n"));
        assert!(text.ends_with("\r\n2500\r\n"));
    }

    #[test]
    fn an_open_result_is_handed_to_the_worker_with_the_loaded_rows() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("open.csv");
        let (columns, rows) = loaded();
        let (sender, inbox) = mpsc::channel();
        assert_eq!(
            job(path.clone(), Some(sender), false).write(&columns, &rows),
            Ok(None)
        );
        let Ok(Command::Export {
            id: 7,
            export,
            stop,
        }) = inbox.try_recv()
        else {
            panic!("the worker gets the export");
        };
        assert!(!stop.cancelled());
        assert_eq!(export.finish(&stop), Ok(2500), "the loaded rows come first");
        assert!(path.exists());
    }

    #[test]
    fn a_cancelled_export_keeps_the_destination_and_closes_the_result() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let path = temp.path().join("kept.csv");
        std::fs::write(&path, "before").expect("existing file");
        let (columns, rows) = loaded();
        let (sender, inbox) = mpsc::channel();
        let error = job(path.clone(), Some(sender), true)
            .write(&columns, &rows)
            .expect_err("cancelled");
        assert_eq!(error, t!("database.error.interrupted"));
        assert!(matches!(inbox.try_recv(), Ok(Command::Stop)));
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            Some("before")
        );
        let left = std::fs::read_dir(temp.path()).expect("directory").count();
        assert_eq!(left, 1, "no temporary file is left");
    }

    /// PR #45 review: an export that fails before the worker takes it must not leave
    /// the worker's cursor, and SQLite's lock on the file, open.
    #[test]
    fn a_failed_export_releases_the_open_cursor() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let file = temp.path().join("app.db");
        rusqlite::Connection::open(&file)
            .and_then(|db| {
                db.execute_batch(
                    "CREATE TABLE items (id INTEGER);
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10)
                     INSERT INTO items SELECT i FROM n;",
                )
            })
            .expect("database");
        let root = temp.path().to_path_buf();
        let worker = worker::spawn(
            Box::new(move || Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)),
            || {},
        );
        worker
            .commands
            .send(Command::Query {
                id: 7,
                sql: "SELECT id FROM items".into(),
                want: 3,
            })
            .expect("worker runs");
        loop {
            match worker.events.recv_timeout(Duration::from_secs(10)) {
                Ok(worker::Event::Page { last: false, .. }) => break,
                Ok(worker::Event::Connected { .. }) => {}
                _ => panic!("the first page arrives"),
            }
        }
        let missing = temp.path().join("missing").join("out.csv");
        let (columns, rows) = loaded();
        let sender = worker.commands.clone();
        assert!(
            job(missing, Some(sender), false)
                .write(&columns, &rows)
                .is_err()
        );
        let writer = rusqlite::Connection::open(&file).expect("writer");
        writer
            .busy_timeout(Duration::from_secs(5))
            .expect("busy timeout");
        let written = writer.execute("INSERT INTO items VALUES (0)", []);
        assert!(
            written.is_ok(),
            "the cursor still locks the file: {written:?}"
        );
        // The worker, kept to here so its channel stayed open, serves the next query.
        worker
            .commands
            .send(Command::Query {
                id: 8,
                sql: "SELECT count(*) FROM items".into(),
                want: 1,
            })
            .expect("worker runs");
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(worker::Event::Page { id: 8, rows, .. }) => {
                assert_eq!(rows, [vec![Some("11".to_owned())]]);
            }
            _ => panic!("the next query runs"),
        }
    }

    #[test]
    fn closing_keeps_a_complete_result_complete() {
        let mut open = Output::new("dev/app", 1, Table::default(), Rest::Open, Duration::ZERO);
        open.close(None, false);
        assert_eq!(open.rest, Rest::Closed);
        let mut complete = Output::new(
            "dev/app",
            2,
            Table::default(),
            Rest::Complete,
            Duration::ZERO,
        );
        complete.close(Some("Zapisano".into()), false);
        assert_eq!(complete.rest, Rest::Complete);
        let rows = crate::i18n::plural("database.rows", 0);
        assert_eq!(complete.status(), format!("{rows} · 0 ms"));
        assert_eq!(
            open.status(),
            t!("database.result.closed", rows = rows, ms = 0)
        );
    }
}
