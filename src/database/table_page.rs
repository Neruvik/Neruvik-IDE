//! The page of a table in a tab of the editor: its rows, what it is made of, and the statement that
//! makes it. It is the same for every engine; cells and indexes can be changed for `MySQL`.

mod change;
mod read;
mod rows;
mod structure;

use super::tree::Field;
use super::{App, Context, Kind, Source, Table, TableName, TryRecvError, Ui, grid, mpsc};
use crate::badge::{Badge, Tone};
use crate::message::Message;
use crate::pal;
use crate::tabs::{self, Tab, TabStrip};
use crate::theme::{tab, text};
use crate::tools::Tool;
use crate::ui::menu_icons::{self, MenuIcon};
use change::Dialog;
use egui::{Align, Layout, Margin, Rect, RichText, UiBuilder, vec2};
use neruvik_database::protocol::{CellChange, MysqlOperation, MysqlReply};
use read::{Reply, Rows, Server, Structure, Wanted};
use std::borrow::Cow;

/// How many rows a page has.
const PAGE: usize = 100;
/// The bar above the rows.
const BAR: f32 = 40.0;
/// At the ends of the bars.
const EDGE: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Part {
    #[default]
    Rows,
    Structure,
    Ddl,
}

/// Only the rows with this value in the column.
#[derive(Clone, Debug, PartialEq)]
struct Filter {
    column: String,
    value: String,
}

/// What a thread of the page gives back.
enum Done {
    Read(Box<Reply>),
    Cells(Result<MysqlReply, String>),
    Index(Result<MysqlReply, String>),
}

struct Job {
    done: mpsc::Receiver<Done>,
    /// Something in the database changes, so the page has to stay.
    writes: bool,
}

/// The sections of the structure that are folded.
#[derive(Default)]
struct Folded {
    columns: bool,
    indexes: bool,
    relations: bool,
}

/// An open table.
pub(super) struct Page {
    source: Source,
    environment: String,
    table: TableName,
    part: Part,
    structure: Option<Structure>,
    /// Why the structure is not there.
    structure_error: Option<String>,
    /// The types of the columns, for the titles of the rows.
    fields: Vec<Field>,
    /// The rows with the changes in them.
    rows: Option<Rows>,
    /// Which rows those are.
    shown: Wanted,
    /// Which rows are wanted.
    wanted: Wanted,
    error: Option<String>,
    column: String,
    value: String,
    view: grid::View,
    typing: Option<grid::Typing>,
    /// The cells that are not in the database yet.
    changes: Vec<CellChange>,
    dialog: Option<Dialog>,
    job: Option<Job>,
    folded: Folded,
}

/// What a person asked for on the page.
enum Action {
    Load,
    /// Reads the structure again too.
    Reload,
    Save,
    Index(String),
    Open(TableName),
    Attach(String),
    Export,
    Close,
}

impl Page {
    fn new(source: &Source, environment: &str, table: &TableName) -> Self {
        Self {
            source: source.clone(),
            environment: environment.to_owned(),
            table: table.clone(),
            part: Part::default(),
            structure: None,
            structure_error: None,
            fields: Vec::new(),
            rows: None,
            shown: Wanted::default(),
            wanted: Wanted::default(),
            error: None,
            column: String::new(),
            value: String::new(),
            view: grid::View::default(),
            typing: None,
            changes: Vec::new(),
            dialog: None,
            job: None,
            folded: Folded::default(),
        }
    }

    fn is(&self, source: &str, environment: &str, table: &TableName) -> bool {
        self.source.name == source && self.environment == environment && self.table == *table
    }

    fn receive(&mut self, done: Done) -> Option<Action> {
        match done {
            Done::Read(reply) => {
                match reply.structure {
                    Some(Ok(structure)) => self.take_structure(structure),
                    Some(Err(error)) => self.structure_error = Some(error),
                    None => {}
                }
                match reply.rows {
                    Ok(rows) => self.take_rows(rows),
                    Err(error) => self.error = Some(error),
                }
                None
            }
            Done::Cells(reply) => self.receive_cells(reply),
            Done::Index(Ok(_)) => Some(Action::Reload),
            Done::Index(Err(error)) => {
                self.error = Some(error);
                None
            }
        }
    }

    fn take_structure(&mut self, structure: Structure) {
        let fields = structure.columns.iter().map(|column| Field {
            name: column.name.clone(),
            kind: short(&column.kind).to_owned(),
            key: column.key,
        });
        self.fields = fields.collect();
        self.structure = Some(structure);
        self.structure_error = None;
    }

    /// Has changes that are not in the database, or writes them now.
    fn busy(&self) -> bool {
        !self.changes.is_empty() || self.writes()
    }

    fn writes(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.writes)
    }

    fn take_rows(&mut self, rows: Rows) {
        // The cell can be at another place in the new rows.
        if let Some(typing) = self.typing.take() {
            self.put(typing.row, typing.column, Some(typing.text));
        }
        if self.shown == self.wanted {
            let key = self
                .view
                .chosen()
                .and_then(|(row, _)| self.key(&self.table(), row));
            if key.is_some() {
                let mut all = 0..rows.table.rows.len();
                self.view
                    .follow(all.find(|row| self.key(&rows.table, *row) == key));
            }
        } else {
            self.view.leave();
        }
        self.shown = self.wanted.clone();
        self.error = None;
        if !rows.table.columns.contains(&self.column) {
            self.column = rows.table.columns.first().cloned().unwrap_or_default();
        }
        self.rows = Some(rows);
        self.put_changes();
    }
}

/// The type of a column without its length, which is in the structure.
fn short(kind: &str) -> &str {
    kind.split_once('(')
        .map_or(kind, |(short, _)| short.trim_end())
}

impl App {
    /// Opens a table in a tab, or goes to the one that has it.
    pub(super) fn open_table(&mut self, source: &Source, table: &TableName, ctx: &Context) {
        if source.kind == Kind::Sqlite && source.path.trim() == ":memory:" {
            // Only the connection of the queries can see it.
            self.preview_table(source, table, ctx);
            return;
        }
        let known = self
            .db
            .tables
            .iter()
            .find(|(_, page)| page.is(&source.name, &self.environment, table));
        if let Some((&id, _)) = known {
            self.show_tool(Tool::Table(id));
            return;
        }
        self.db.next_id += 1;
        let id = self.db.next_id;
        let page = Page::new(source, &self.environment, table);
        self.db.tables.insert(id, page);
        self.show_tool(Tool::Table(id));
        self.read_table(id, ctx);
    }

    pub(crate) fn table_open(&self, id: u64) -> bool {
        self.db.tables.contains_key(&id)
    }

    pub(crate) fn table_title(&self, id: u64) -> Option<String> {
        let page = self.db.tables.get(&id)?;
        Some(page.table.name.clone())
    }

    /// Whether a page has cells that are not in the database, which closing would lose.
    pub(crate) fn table_dirty(&self, id: u64) -> bool {
        let page = self.db.tables.get(&id);
        page.is_some_and(|page| !page.changes.is_empty())
    }

    pub(crate) fn tables_dirty(&self) -> bool {
        self.db.tables.keys().any(|id| self.table_dirty(*id))
    }

    /// The table of the page in front, when it is of this source.
    pub(super) fn table_in_front(&self, source: &str) -> Option<&TableName> {
        let Some(Tool::Table(id)) = self.tool else {
            return None;
        };
        let page = self.db.tables.get(&id)?;
        (page.source.name == source && page.environment == self.environment).then_some(&page.table)
    }

    /// Closes the page. With changes it asks first, and while it writes it stays.
    pub(crate) fn close_table(&mut self, id: u64) {
        let Some(page) = self.db.tables.get_mut(&id) else {
            return;
        };
        if page.writes() {
            self.status = t!("database.table.writing").into_owned();
        } else if page.changes.is_empty() {
            self.db.tables.remove(&id);
        } else {
            page.dialog = Some(Dialog::Close);
            self.show_tool(Tool::Table(id));
        }
    }

    /// Takes over a source that was edited, for the tables that are open.
    pub(super) fn source_changed(&mut self, before: &str, source: &Source, ctx: &Context) {
        let mut read = Vec::new();
        for (id, page) in &mut self.db.tables {
            if page.source.name == before && page.environment == self.environment {
                if page.busy() {
                    // The changes are for the server they were made on.
                    page.source.read_only = source.read_only;
                    continue;
                }
                page.source = source.clone();
                read.push(*id);
            }
        }
        for id in read {
            self.reload_table(id, ctx);
        }
    }

    /// Closes the tables of a source that is gone, but not those with changes.
    pub(super) fn source_gone(&mut self, name: &str) {
        let environment = &self.environment;
        self.db.tables.retain(|_, page| {
            page.busy() || page.source.name != name || page.environment != *environment
        });
    }

    fn reload_table(&mut self, id: u64, ctx: &Context) {
        if let Some(page) = self
            .db
            .tables
            .get_mut(&id)
            .filter(|page| page.job.is_none())
        {
            page.structure = None;
            self.read_table(id, ctx);
        }
    }

    fn server(&self, source: &Source, environment: &str) -> Option<Server> {
        let root = self.workspace.as_ref()?.root().to_path_buf();
        let source = source.clone();
        Some(Server {
            client: self.db.engine_host(source.kind).client(),
            secret: super::stored_password(&root, environment, &source.name),
            root,
            source,
        })
    }

    /// Runs `work` on a thread for the page, which shows what it gives back.
    fn table_job(
        &mut self,
        id: u64,
        writes: bool,
        ctx: &Context,
        work: impl FnOnce(Server) -> Done + Send + 'static,
    ) {
        let Some(page) = self.db.tables.get(&id).filter(|page| page.job.is_none()) else {
            return;
        };
        let kind = page.source.kind;
        let enabled = self.db.engine_enabled(kind);
        let server = self.server(&page.source, &page.environment);
        let Some(page) = self.db.tables.get_mut(&id) else {
            return;
        };
        let Some(server) = server.filter(|_| enabled) else {
            let driver = kind.title();
            let error = t!("database.error.engine_disabled", driver = driver);
            page.error = Some(error.into_owned());
            return;
        };
        let (sender, done) = mpsc::channel();
        page.job = Some(Job { done, writes });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // The page may be closed by now.
            let _ = sender.send(work(server));
            ctx.request_repaint();
        });
    }

    /// Runs a query of the editor in a session that can only read, and shows its rows in the dock.
    pub(super) fn read_only_query(
        &mut self,
        source: &Source,
        sql: String,
        summary: String,
        ctx: &Context,
    ) {
        if self.db.pending.is_some() {
            return;
        }
        let Some(server) = self.server(source, &self.environment) else {
            return;
        };
        let key = format!("{}/{}", self.environment, source.name);
        if let Some(Ok(output)) = &self.db.result
            && output.rest == super::Rest::Open
        {
            self.db.stop(&output.key);
        }
        self.db.next_id += 1;
        let id = self.db.next_id;
        self.db.pending = Some(super::Pending::new(
            key.clone(),
            id,
            super::Wait::Query(summary),
        ));
        let (notices, ctx) = (self.db.notices.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            let read = super::Notice::Read(server.query(sql));
            super::notify(&notices, &ctx, key, id, read);
        });
    }

    fn read_table(&mut self, id: u64, ctx: &Context) {
        let Some(page) = self.db.tables.get(&id) else {
            return;
        };
        let table = page.table.clone();
        let (known, wanted) = (page.structure.clone(), page.wanted.clone());
        self.table_job(id, false, ctx, move |server| {
            Done::Read(Box::new(server.read(&table, known.as_ref(), &wanted)))
        });
    }

    fn change_table(&mut self, id: u64, operation: MysqlOperation, ctx: &Context) {
        let allowed = self.db.tables.get(&id).is_some_and(Page::writable);
        if !allowed {
            return;
        }
        let cells = matches!(operation, MysqlOperation::Edit { .. });
        self.table_job(id, true, ctx, move |server| {
            let reply = server.change(operation);
            if cells {
                Done::Cells(reply)
            } else {
                Done::Index(reply)
            }
        });
    }

    pub(crate) fn poll_tables(&mut self, ctx: &Context) {
        let mut actions = Vec::new();
        for (id, page) in &mut self.db.tables {
            let Some(job) = &page.job else {
                continue;
            };
            let done = match job.done.try_recv() {
                Ok(done) => done,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => {
                    page.job = None;
                    page.error = Some(t!("database.error.no_result").into_owned());
                    continue;
                }
            };
            page.job = None;
            if let Some(action) = page.receive(done) {
                actions.push((*id, action));
            }
        }
        for (id, action) in actions {
            self.status = t!("database.table.saved").into_owned();
            self.table_action(id, action, ctx);
        }
    }

    /// The tab of a table.
    pub(crate) fn table_page(&mut self, ui: &mut Ui, id: u64, ctx: &Context) {
        let Some(mut page) = self.db.tables.remove(&id) else {
            return;
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        let version = self.db.versions.get(&page.source.name);
        let selected = page.strip(ui, id, version.map(String::as_str));
        let code = crate::grammars::grammar(&self.syntax, "sql")
            .map(|(syntax, set)| (syntax, set, &self.themes.themes[crate::ui::CODE_THEME]));
        let mut action = tabs::panel(ui, selected, |ui| {
            if let Some(error) = &page.error {
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        Message::error(error).code().highest(120.0).show(ui)
                    });
            }
            match page.part {
                Part::Rows => page.rows_part(ui, code),
                Part::Structure => page.structure_part(ui),
                Part::Ddl => {
                    page.ddl_part(ui, code);
                    None
                }
            }
        });
        action = page.dialog_ui(ctx).or(action);
        self.db.tables.insert(id, page);
        if let Some(action) = action {
            self.table_action(id, action, ctx);
        }
    }

    fn table_action(&mut self, id: u64, action: Action, ctx: &Context) {
        let Some(page) = self.db.tables.get(&id) else {
            return;
        };
        match action {
            Action::Load => self.read_table(id, ctx),
            Action::Reload => self.reload_table(id, ctx),
            Action::Save => {
                if let Some(operation) = page.cells_operation() {
                    self.change_table(id, operation, ctx);
                }
            }
            Action::Index(sql) => self.change_table(id, MysqlOperation::Statement(sql), ctx),
            Action::Open(table) => {
                let source = page.source.clone();
                self.open_table(&source, &table, ctx);
            }
            Action::Attach(text) => {
                let place = format!("{} \u{b7} {}", page.source.name, page.table.display());
                self.attach_table(place, &text);
            }
            Action::Export => self.export_table(id),
            Action::Close => {
                self.db.tables.remove(&id);
                self.prune_tools();
            }
        }
    }

    fn attach_table(&mut self, place: String, text: &str) {
        let text: String = text.chars().take(12_000).collect();
        self.attachment = Some(crate::Attachment {
            path: place.into(),
            first_line: 1,
            last_line: text.lines().count().max(1),
            text,
            database: true,
        });
        self.panels.show(crate::tool_windows::Panel::Agent);
        self.agent_activity = false;
    }

    /// Writes the rows of the page that is shown.
    fn export_table(&mut self, id: u64) {
        let Some(page) = self.db.tables.get(&id) else {
            return;
        };
        let Some(rows) = &page.rows else {
            return;
        };
        let mut dialog = rfd::FileDialog::new()
            .set_file_name(format!("{}.csv", page.table.name))
            .add_filter("CSV", &["csv"]);
        if let Some(workspace) = &self.workspace {
            dialog = dialog.set_directory(workspace.root());
        }
        let Some(path) = dialog.save_file() else {
            return;
        };
        let written =
            super::csv::Export::create(&path, &rows.table.columns).and_then(|mut file| {
                file.rows(&rows.table.rows)?;
                file.finish(&super::csv::Fate::default())
            });
        self.status = match written {
            Ok(count) => {
                let rows = crate::i18n::plural("database.rows", count);
                t!(
                    "database.result.exported",
                    rows = rows,
                    path = path.display()
                )
                .into_owned()
            }
            Err(error) => error,
        };
    }
}

impl Page {
    /// The parts of the page, and at the right where the table is. Gives back the id of the
    /// selected tab.
    fn strip(&mut self, ui: &mut Ui, id: u64, version: Option<&str>) -> egui::Id {
        let bar = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), tab::HEIGHT));
        let tabs = [
            Tab::new(Part::Rows, t!("database.table.rows")),
            Tab::new(Part::Structure, t!("database.table.structure")),
            Tab::new(Part::Ddl, "DDL"),
        ];
        let room = (bar.width() - 260.0).max(0.0);
        let shown = ui
            .push_id(("table-page", id), |ui| {
                TabStrip::new(t!("database.table.parts"), tabs)
                    .inset(4.0)
                    .room(room)
                    .show(ui, &mut self.part)
            })
            .inner;
        let place = shown.rest.intersect(bar).shrink2(vec2(EDGE, 0.0));
        let layout = Layout::right_to_left(Align::Center);
        let mut ui = ui.new_child(UiBuilder::new().max_rect(place).layout(layout));
        ui.set_clip_rect(place.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing.x = 8.0;
        if self.source.read_only {
            let badge = Badge::new(t!("database.table.read_only"), Tone::Neutral);
            ui.add(badge)
                .on_hover_text(t!("database.table.read_only.about"));
            let (lock, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
            menu_icons::paint(&ui, lock, MenuIcon::Lock, pal().muted);
        }
        if self.job.is_some() {
            ui.add(egui::Spinner::new().size(crate::theme::control::ICON));
        }
        let engine = match version {
            Some(version) => format!("{} {version}", self.source.kind.title()),
            None => self.source.kind.title().to_owned(),
        };
        let place = match self.source.kind {
            Kind::Sqlite => self.source.path.trim(),
            Kind::Mysql | Kind::Postgres => self.source.database.trim(),
        };
        let parts = [self.source.name.as_str(), &engine, place];
        let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        let about = RichText::new(parts.join(" \u{b7} ")).size(text::SMALL);
        ui.add(egui::Label::new(about.color(pal().muted)).truncate());
        shown.selected
    }

    /// Whether something in the table can be changed at all.
    fn writable(&self) -> bool {
        self.source.kind == Kind::Mysql && !self.source.read_only
    }

    /// The name for a statement, with the schema where there is one.
    fn quoted(&self) -> String {
        self.table.quoted(self.source.kind)
    }

    fn table(&self) -> Cow<'_, Table> {
        self.rows
            .as_ref()
            .map_or_else(Cow::default, |rows| Cow::Borrowed(&rows.table))
    }
}

#[cfg(test)]
mod tests;
