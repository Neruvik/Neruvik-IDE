//! What the dock says about the request behind a response: the line above the status with its
//! name and address, the tab with everything that was sent, and the tab with the earlier
//! exchanges of the same request.

use super::{
    history::{self, Summary},
    history_view::{clock_text, date_text, duration_text, history_dir, method_color, size_text},
    sent::Sent,
    view::{LOW_DOCK, header_line, json_line_indented, mono, status_color},
};
use crate::button::ActionButton;
use crate::theme::control;
use crate::{
    App, Color32, Frame, PathBuf, RichText, Ui,
    chrome::{cut_text, text_cell},
    pal,
};
use egui::{FontId, Rect, Sense, Stroke, vec2};

const ROW: f32 = 28.0;

/// How far the texts are set in from the edges of the dock.
const SIDE: f32 = 16.0;

/// The exchanges of the project as they were last read from the history.
#[derive(Default)]
pub(super) struct Past {
    /// The folder of the history `entries` are from.
    folder: PathBuf,
    entries: Vec<Summary>,
    fresh: bool,
}

impl Past {
    /// The files are looked at again before the exchanges are shown.
    pub(super) fn expire(&mut self) {
        self.fresh = false;
    }

    /// Reads what is new in `folder`. An entry never changes once it is written, so what is
    /// known is kept.
    fn update(&mut self, folder: PathBuf) {
        if self.fresh && self.folder == folder {
            return;
        }
        let known = std::mem::take(&mut self.entries);
        self.entries = history::refresh(&folder, known);
        self.folder = folder;
        self.fresh = true;
    }
}

/// What was clicked among the earlier exchanges.
enum Click {
    /// This entry, to be opened in the history.
    Entry(PathBuf),
    /// The history, with the entries of the request.
    All,
}

/// The least width the request needs beside the tabs.
const ROOM: f32 = 160.0;

impl App {
    /// Whether the request has no line of its own: a low dock shows it beside the tabs, which
    /// leaves the room to the response.
    fn request_beside_tabs(&self) -> bool {
        let live = self
            .http
            .stream
            .as_ref()
            .is_some_and(super::live::View::is_open)
            || self
                .http
                .socket
                .as_ref()
                .is_some_and(super::websocket::View::is_live);
        self.http.low && !live
    }

    /// `Users  GET  http://a.test/users` above the status of the response.
    pub(super) fn request_line(&mut self, ui: &mut Ui) {
        self.http.low = ui.available_height() < LOW_DOCK;
        let Some(sent) = self.http.sent.clone() else {
            return;
        };
        if self.request_beside_tabs() {
            return;
        }
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
        request_cells(ui, rect.shrink2(vec2(SIDE, 0.0)), &sent);
        crate::chrome::bottom_border(ui, rect, pal().soft_line);
    }

    /// The request in what the tabs leave of their strip, in a low dock.
    pub(super) fn request_on_strip(&self, ui: &mut Ui, room: Rect) {
        // Between a method and a status there has to be something of the address.
        let fits = self.http.low && room.width() >= ROOM;
        if let Some(sent) = self.http.sent.as_ref().filter(|_| fits) {
            request_cells(ui, room, sent);
        }
    }

    /// The tab with what was sent.
    pub(super) fn request_tab(&self, ui: &mut Ui) {
        let Some(sent) = &self.http.sent else {
            return;
        };
        egui::ScrollArea::both()
            .id_salt("http-sent")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 8))
                    .show(ui, |ui| sent_text(ui, sent));
            });
    }

    /// The tab with the earlier exchanges of the request, whatever its environment, variables and
    /// body were then.
    pub(super) fn past_tab(&mut self, ui: &mut Ui) {
        let Some(sent) = self.http.sent.clone() else {
            return;
        };
        let Some(folder) = self.workspace.as_ref().map(|w| history_dir(w.root())) else {
            return;
        };
        self.http.past.update(folder);
        let entries: Vec<&Summary> = self
            .http
            .past
            .entries
            .iter()
            .filter(|entry| entry.origin.is_same_request(&sent.origin))
            .collect();
        let shown = self.http.history_file.as_deref();
        match past_rows(ui, &entries, shown) {
            Some(Click::Entry(path)) => self.open_http_history_of(&sent.origin, Some(path)),
            Some(Click::All) => self.open_http_history_of(&sent.origin, None),
            None => {}
        }
    }
}

/// The name, the method and the address in `rect`, and the button that copies the address.
fn request_cells(ui: &mut Ui, rect: Rect, sent: &Sent) {
    const GAP: f32 = 10.0;
    let label = t!("http.request.copy_url");
    let copy = ActionButton::secondary(label).row();
    let width = copy.width(ui).ceil();
    let button = Rect::from_center_size(
        egui::pos2(rect.right() - width / 2.0, rect.center().y),
        vec2(width, control::ROW),
    );
    let right = button.left() - GAP;
    // Without a name, the request is called by its address, which is there anyway.
    let mut left = rect.left();
    if button.left() < left {
        return;
    }
    let mut put = |text: &str, most: f32, font: FontId, color: Color32| {
        let room = (right - left).clamp(0.0, most);
        let galley = cut_text(ui, text, room, font, color);
        let size = galley.size();
        ui.painter().galley(
            egui::pos2(left, rect.center().y - size.y / 2.0),
            galley,
            color,
        );
        left += size.x + GAP;
    };
    if sent.origin.template.is_empty() {
        let half = (right - rect.left()) * 0.45;
        put(
            &sent.origin.name,
            half,
            FontId::proportional(13.0),
            pal().ink,
        );
    }
    let label_color = method_color(sent.label());
    put(sent.label(), 90.0, FontId::monospace(11.0), label_color);
    put(&sent.url, f32::MAX, mono(12.0), pal().muted);
    let about = ui.interact(
        Rect::from_min_max(rect.min, egui::pos2(right, rect.bottom())),
        ui.scope_id().with("http-request-line"),
        Sense::hover(),
    );
    let text = format!("{} {}", sent.label(), sent.url);
    let access = t!("http.request.access", name = sent.origin.title());
    about.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, access.as_ref()));
    about.on_hover_text(format!("{}\n{text}", sent.origin.title()));
    if ui.put(button, copy).clicked() {
        ui.ctx().copy_text(sent.url.clone());
    }
}

/// The request line, the headers and the body.
fn sent_text(ui: &mut Ui, sent: &Sent) {
    ui.spacing_mut().item_spacing.y = 1.0;
    let first = RichText::new(format!("{} {}", sent.label(), sent.url));
    ui.add(egui::Label::new(first.monospace().size(12.0).color(pal().ink)).extend());
    if let Some(environment) = &sent.origin.environment {
        let text = t!("http.request.environment", name = environment);
        ui.label(RichText::new(text).size(11.5).color(pal().muted));
    }
    for (name, value) in &sent.headers {
        ui.add(egui::Label::new(header_line(name, value)).extend());
    }
    if !sent.body.is_empty() {
        ui.add_space(8.0);
        for line in sent.body.lines() {
            ui.add(egui::Label::new(json_line_indented(line, 12.0, 0.0)).extend());
        }
    }
    ui.add_space(12.0);
    if sent.body_cut {
        note(ui, &t!("http.request.cut"));
    }
    note(ui, &t!("http.request.note"));
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(pal().muted));
}

/// Where the columns of a row start, and where the last one ends.
fn columns(rect: Rect) -> [f32; 7] {
    let left = rect.left() + SIDE;
    let right = rect.right() - SIDE;
    // The address gives way first: the exchanges differ by their time, environment and status.
    let environment = (rect.width() * 0.14).clamp(56.0, 150.0);
    let status = left + 160.0 + environment;
    let size = (right - 70.0).max(status + 126.0);
    [
        left,
        left + 160.0,
        status,
        status + 54.0,
        status + 126.0,
        size,
        right,
    ]
}

/// The exchanges, the newest first. `shown` is the file of the one the dock shows.
fn past_rows(ui: &mut Ui, entries: &[&Summary], shown: Option<&std::path::Path>) -> Option<Click> {
    let mut click = None;
    let bar = Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let count = crate::i18n::plural("http.past.count", entries.len());
                ui.label(RichText::new(count).size(12.0).color(pal().muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let open = ActionButton::secondary(t!("http.past.open")).row();
                    if ui.add(open).clicked() {
                        click = Some(Click::All);
                    }
                });
            });
        });
    crate::chrome::bottom_border(ui, bar.response.rect, pal().soft_line);
    if entries.is_empty() {
        Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 8))
            .show(ui, |ui| note(ui, &t!("http.past.empty")));
        return click;
    }
    let area = egui::ScrollArea::vertical()
        .id_salt("http-past")
        .auto_shrink([false, false]);
    crate::chrome::show_rows(ui, area, ROW, entries.len(), |ui, range| {
        for entry in &entries[range] {
            let current = shown.is_some_and(|file| entry.path.ends_with(file));
            if past_row(ui, entry, current) {
                click = Some(Click::Entry(entry.path.clone()));
            }
        }
    });
    click
}

/// One exchange: when, where, what came of it and the address; whether it was clicked.
fn past_row(ui: &mut Ui, entry: &Summary, current: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().hover);
    } else if current {
        ui.painter().rect_filled(rect, 0.0, pal().active);
    }
    let started = format!("{} {}", date_text(entry.started), clock_text(entry.started));
    let environment = entry.origin.environment.as_deref().unwrap_or("—");
    let (status, status_ink) = if entry.status == 0 {
        (t!("http.run.error").into_owned(), pal().error)
    } else {
        (entry.status.to_string(), status_color(entry.status))
    };
    response.widget_info(|| {
        let name = format!("{status} {environment} {}", entry.target());
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    let (elapsed, size) = if entry.status == 0 {
        ("—".to_owned(), "—".to_owned())
    } else {
        (duration_text(entry), size_text(entry.size))
    };
    let small = FontId::proportional(12.0);
    let at = columns(rect);
    let cells = [
        (started.as_str(), mono(11.5), pal().muted),
        (environment, small.clone(), pal().ink),
        (&status, small.clone(), status_ink),
        (&elapsed, small.clone(), pal().muted),
        (&entry.url, mono(12.0), pal().ink),
        (&size, small, pal().muted),
    ];
    for (index, text) in cells.into_iter().enumerate() {
        let width = at[index + 1] - at[index] - 10.0;
        text_cell(ui, rect, (at[index], width), text);
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0_f32, pal().soft_line),
    );
    response
        .on_hover_text(format!("{} {}", entry.label(), entry.url))
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        RunUiQuiet as _,
        http::{
            stream_tests::{app_in, until},
            tabs::Tab,
        },
    };
    use std::{fs, io};

    /// The texts the dock paints in a room of this size.
    fn painted(app: &mut App, ctx: &egui::Context, size: egui::Vec2) -> Vec<String> {
        let mut texts = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..egui::RawInput::default()
            };
            let output = ctx.run_ui_quiet(input, |ui| app.http_response(ui));
            texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    /// Writes `text` as the open file and sends its request at `line`. Nothing listens at the
    /// addresses of these tests.
    fn send(app: &mut App, ctx: &egui::Context, text: &str, line: usize) {
        let tab = app.active.expect("an open file");
        app.tabs[tab].text = text.to_owned();
        app.start_http(line, None, ctx);
        until(app, ctx, "the error", |app| app.http.job.is_none());
    }

    const WIDE: egui::Vec2 = vec2(1200.0, 600.0);

    #[test]
    fn the_dock_says_what_was_sent_even_without_a_response_or_a_history_entry() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let text = "### Make\n# @no-log\nPOST http://127.0.0.1:1/items?x=1\nX-Trace: 42\nContent-Type: application/json\n\n{\"a\":1}\n";
        fs::write(dir.path().join("api.http"), text)?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        send(&mut app, &ctx, text, 2);
        // The line has room of its own in a high dock, and is beside the tabs in a low one.
        for size in [WIDE, vec2(1200.0, 180.0)] {
            let texts = painted(&mut app, &ctx, size);
            for wanted in ["Make", "POST", "http://127.0.0.1:1/items?x=1", "Copy URL"] {
                assert!(
                    texts.iter().any(|text| text == wanted),
                    "{wanted}: {texts:?}"
                );
            }
        }
        app.http.tab = Tab::Request;
        let texts = painted(&mut app, &ctx, WIDE);
        for wanted in ["X-Trace: 42", "  \"a\": 1"] {
            assert!(
                texts.iter().any(|text| text == wanted),
                "{wanted}: {texts:?}"
            );
        }
        app.http.tab = Tab::History;
        let texts = painted(&mut app, &ctx, WIDE);
        assert!(texts.iter().any(|text| text.starts_with("Nothing saved")));
        Ok(())
    }

    #[test]
    fn the_history_of_a_request_survives_another_address_and_body() -> io::Result<()> {
        let file = |port: u16, body: &str| {
            format!(
                "@host = http://127.0.0.1:{port}\n\n### Make\nPOST {{{{host}}}}/items\n\n{body}\n\n###\nGET {{{{host}}}}/list\n\n###\nGET {{{{host}}}}/other\n"
            )
        };
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("api.http"), file(1, "one"))?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        for (port, body) in [(1, "one"), (2, "two")] {
            for line in [3, 8, 11] {
                send(&mut app, &ctx, &file(port, body), line);
            }
        }
        let addresses = |app: &mut App| {
            app.http.tab = Tab::History;
            let mut urls: Vec<String> = painted(app, &ctx, WIDE)
                .into_iter()
                .filter(|text| text.starts_with("http://"))
                .collect();
            // The one above the status is the request itself.
            urls.remove(0);
            urls.sort();
            urls
        };
        let both = |path: &str| [1, 2].map(|port| format!("http://127.0.0.1:{port}/{path}"));
        assert_eq!(addresses(&mut app), both("other"));
        send(&mut app, &ctx, &file(1, "one"), 3);
        let [first, second] = both("items");
        assert_eq!(addresses(&mut app), [first.clone(), first, second]);

        // The history opens with the same entries, whether the request has a name or not.
        let origin = app.http.sent.as_ref().expect("a request").origin.clone();
        app.open_http_history_of(&origin, None);
        let view = app.http.history.as_ref().expect("the history");
        assert_eq!(view.shown_urls().len(), 3);
        Ok(())
    }
}
