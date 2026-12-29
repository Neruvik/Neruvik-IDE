//! The response of the last request, drawn in the dock: the status line, the headers
//! folded under it, the body, and the notes about what was captured, saved and kept.

use super::{
    body_file,
    graphql::{self, Errors},
    response_body,
    tabs::Tab,
};
use crate::badge::{Badge, Tone};
use crate::button::ActionButton;
use crate::message::Message;
use crate::tabs;
use crate::theme::text;
use crate::{App, Color32, Frame, RichText, Ui, pal};
use egui::{FontId, TextFormat, text::LayoutJob};

/// What the buttons of the status row ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    OpenInEditor,
    ShowFile,
    CopyBody,
    Search,
}

/// What decides which buttons the status row has and which of them work.
#[derive(Clone, Copy)]
struct RowState {
    /// There is a file to show: the body's, or the history entry's.
    has_file: bool,
    /// The body can be opened in an editor tab.
    can_edit: bool,
    /// The response has a body to search.
    can_search: bool,
}

/// The first line of a response: `HTTP 200 OK · 142 ms · 188 B`.
#[derive(Debug, PartialEq)]
struct Status<'a> {
    /// `HTTP 200 OK`.
    line: &'a str,
    code: u16,
    /// What follows the line, such as the time and the size.
    facts: Vec<&'a str>,
}

/// The parts of what `Response::display` made, behind the name of the request.
#[derive(Debug, PartialEq)]
pub(super) struct Parsed<'a> {
    pub(super) name: &'a str,
    status: Option<Status<'a>>,
    headers: Vec<(&'a str, &'a str)>,
    pub(super) body: &'a str,
    /// The text after the name when it is not a response: a message or an error.
    pub(super) message: &'a str,
}

pub(super) fn parse(text: &str) -> Parsed<'_> {
    // An error has no request name before it.
    let (name, rest) = text.split_once('\n').unwrap_or(("", text));
    let (first, after) = rest.split_once('\n').unwrap_or((rest, ""));
    let mut facts = first.split(" · ");
    let line = facts.next().unwrap_or_default();
    let code = line
        .strip_prefix("HTTP ")
        .and_then(|tail| tail.split_whitespace().next())
        .and_then(|code| code.parse().ok());
    let Some(code) = code else {
        return Parsed {
            name,
            status: None,
            headers: Vec::new(),
            body: "",
            message: rest,
        };
    };
    let after = after.strip_prefix('\n').unwrap_or(after);
    let (head, body) = after.split_once("\n\n").unwrap_or((after, ""));
    let headers = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .collect();
    Parsed {
        name,
        status: Some(Status {
            line,
            code,
            facts: facts.collect(),
        }),
        headers,
        body,
        message: "",
    }
}

/// The body of a response as the dock keeps it (name, status line, headers, body).
pub(super) fn response_body(text: &str) -> &str {
    parse(text).body
}

/// The errors of a GraphQL response as the dock shows it (name, status line, headers, body);
/// none for a body too large to read.
pub(super) fn graphql_errors(text: &str) -> Option<Errors> {
    const MAX_READ: usize = 1 << 20;
    let body = parse(text).body;
    (body.len() <= MAX_READ)
        .then(|| graphql::errors(body))
        .flatten()
}

pub(super) fn status_color(code: u16) -> Color32 {
    match code {
        200..=299 => pal().green,
        500.. => pal().error,
        _ => pal().amber,
    }
}

/// The media type of the response, without its parameters.
fn content_type<'a>(headers: &[(&'a str, &'a str)]) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, value)| value.split(';').next())
        .map(str::trim)
}

pub(super) fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// One line of a body that is not colored, set in from the edge.
pub(super) fn plain_line(line: &str, size: f32) -> LayoutJob {
    plain_line_indented(line, size, ROW_INDENT)
}

/// One line of a body that is not colored, its first character set in by `indent`.
pub(super) fn plain_line_indented(line: &str, size: f32, indent: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = TextFormat {
        font_id: mono(size),
        color: pal().ink,
        ..TextFormat::default()
    };
    job.append(line, indent, format);
    job
}

/// `Headers 7`: the name in the text color, the count muted.
/// A message between the sections of a response.
pub(super) fn framed(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, add);
}

/// The line of a low panel in place of a message: a badge with a text.
fn brief(ui: &mut Ui, badge: Badge, text: &str) {
    Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 4))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = crate::theme::badge::HEIGHT;
            ui.horizontal(|ui| {
                ui.add(badge);
                let text = RichText::new(text).monospace().size(text::SMALL);
                ui.add(egui::Label::new(text.color(pal().ink)).truncate());
            });
        });
}

pub(super) fn headers_title(count: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    let name = format!("{} ", t!("http.response.headers"));
    for (text, color) in [(name, pal().ink), (count.to_string(), pal().muted)] {
        let format = TextFormat {
            font_id: FontId::proportional(12.0),
            color,
            ..TextFormat::default()
        };
        job.append(&text, 0.0, format);
    }
    job
}

/// A header as one label: its name in blue, then its value.
pub(super) fn header_line(name: &str, value: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (text, color) in [
        (format!("{name}: "), pal().blue),
        (value.to_owned(), pal().ink),
    ] {
        let format = TextFormat {
            font_id: mono(12.0),
            color,
            ..TextFormat::default()
        };
        job.append(&text, 0.0, format);
    }
    job
}

/// Below this height the dock drops what it can do without.
pub(super) const LOW_DOCK: f32 = 260.0;

/// How far the body is set in from the dock's edge.
const ROW_INDENT: f32 = 16.0;

/// One line of a JSON body: keys, strings, numbers and words in their own colors.
pub(super) fn json_line(line: &str, size: f32) -> LayoutJob {
    json_line_indented(line, size, ROW_INDENT)
}

/// A line of a JSON body, its first token set in by `indent`.
pub(super) fn json_line_indented(line: &str, size: f32, indent: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut indent = indent;
    let mut add = |text: &str, color: Color32| {
        job.append(
            text,
            std::mem::take(&mut indent),
            TextFormat {
                font_id: mono(size),
                color,
                ..TextFormat::default()
            },
        );
    };
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let end = match first {
            '"' => string_end(rest),
            '-' | '0'..='9' => rest
                .find(|c: char| !matches!(c, '-' | '+' | '.' | 'e' | 'E' | '0'..='9'))
                .unwrap_or(rest.len()),
            c if c.is_ascii_alphabetic() => rest
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(rest.len()),
            c => c.len_utf8(),
        };
        let (token, tail) = rest.split_at(end);
        let color = match first {
            '"' if tail.trim_start().starts_with(':') => pal().blue,
            '"' => pal().green,
            '-' | '0'..='9' => pal().amber,
            c if c.is_ascii_alphabetic() => pal().purple,
            _ => pal().ink,
        };
        add(token, color);
        rest = tail;
    }
    job
}

/// Where the string at the start of `text` ends, after its closing quote.
fn string_end(text: &str) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

impl App {
    /// The dock's view of the last response, or of the results of a run.
    pub(crate) fn http_response(&mut self, ui: &mut Ui) {
        if self.http.batch.as_ref().is_some_and(|batch| batch.multi) {
            self.http_batch_view(ui);
        } else {
            self.http_single_response(ui);
        }
    }

    /// The response in `self.http.result`: its status, headers and body, and the tabs of the
    /// scripts that ran for it.
    pub(super) fn http_single_response(&mut self, ui: &mut Ui) {
        // Taken for the frame instead of copied; the response can be large.
        let text = std::mem::take(&mut self.http.result);
        self.single_response(ui, &text);
        self.http.result = text;
    }

    fn single_response(&mut self, ui: &mut Ui, text: &str) {
        self.request_line(ui);
        if self.http.socket.is_some() {
            let ctx = ui.ctx().clone();
            self.socket_response(ui, &ctx);
            return;
        }
        if self.http.stream.is_some() {
            self.stream_response(ui, text);
            return;
        }
        if text.is_empty() {
            let message = RichText::new(t!("dock.http.empty")).color(pal().muted);
            Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 10))
                .show(ui, |ui| ui.label(message));
            return;
        }
        let parsed = parse(text);
        let tabs = self.http.has_tabs();
        let Some(status) = &parsed.status else {
            if tabs {
                let tab = self.tab_strip(ui);
                tabs::panel(ui, tab, |ui| {
                    if self.http.tab == Tab::Response {
                        self.http_message(ui, &parsed);
                    } else {
                        self.http_tab_content(ui);
                    }
                });
            } else {
                self.http_message(ui, &parsed);
            }
            return;
        };
        let info = self.http.response.info.as_ref();
        let state = RowState {
            has_file: info.is_some() || self.http.history_file.is_some(),
            can_edit: info.is_none_or(|info| info.kind == body_file::Kind::Text),
            can_search: info.is_none_or(|info| info.kind == body_file::Kind::Text),
        };
        let action = Self::status_row(ui, &parsed, status, state, self.http.low);
        self.apply_row_action(ui.ctx(), action, &parsed);
        if tabs {
            let tab = self.tab_strip(ui);
            tabs::panel(ui, tab, |ui| {
                if self.http.tab == Tab::Response {
                    self.response_page(ui, &parsed);
                } else {
                    self.http_tab_content(ui);
                }
            });
        } else {
            self.response_page(ui, &parsed);
        }
    }

    /// The headers and the body of the response.
    fn response_page(&mut self, ui: &mut Ui, parsed: &Parsed<'_>) {
        Self::header_rows(ui, parsed, self.http.low);
        self.response_foot(ui);
        let errors = self.http.graphql_errors.take();
        if let Some(errors) = &errors {
            Self::error_message(ui, errors, self.http.low);
        }
        self.response_body_section(ui, parsed, errors.as_ref());
        self.http.graphql_errors = errors;
    }

    /// The lines under the response: what was captured, saved and kept.
    pub(super) fn notes_panel<'a>(ui: &mut Ui, notes: impl Iterator<Item = &'a String>) {
        let mut notes = notes.peekable();
        if notes.peek().is_none() {
            return;
        }
        egui::Panel::bottom("http-notes")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal().terminal)
                    .inner_margin(egui::Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| {
                for note in notes {
                    let note = RichText::new(note).monospace().size(11.5);
                    ui.add(egui::Label::new(note.color(pal().muted)).extend());
                }
            });
    }

    /// `1 GraphQL error` and the first of them, above the body.
    /// In a low panel they share one line, to leave room for the body.
    fn error_message(ui: &mut Ui, errors: &Errors, low: bool) {
        let count = crate::i18n::plural("http.graphql.errors", errors.count);
        if low {
            brief(ui, Badge::new(count, Tone::Error), &errors.message);
            return;
        }
        framed(ui, |ui| {
            Message::error(&errors.message).title(count).code().show(ui);
        });
    }

    /// Opens the body in a scratch tab, or the file of the history in a tab.
    pub(super) fn apply_row_action(
        &mut self,
        ctx: &egui::Context,
        action: Option<RowAction>,
        parsed: &Parsed<'_>,
    ) {
        let info = self.http.response.info.clone();
        match (action, info) {
            (Some(RowAction::Search), _) => self.http.response.find.toggle(),
            (Some(RowAction::CopyBody), _) => self.copy_response_body(ctx, parsed),
            (Some(RowAction::OpenInEditor), Some(info)) => self.open_response_file(&info),
            (Some(RowAction::ShowFile), Some(info)) => {
                self.apply_card(Some(response_body::Card::Reveal), &info);
            }
            (Some(RowAction::OpenInEditor), None) => self.open_body_as_scratch(parsed),
            (Some(RowAction::ShowFile), None) => {
                if let Some(file) = self.http.history_file.clone() {
                    self.open_tab(&file);
                }
            }
            (None, _) => {}
        }
    }

    /// Opens a body that has no file in a scratch tab.
    fn open_body_as_scratch(&mut self, parsed: &Parsed<'_>) {
        let json = content_type(&parsed.headers).is_some_and(|kind| kind.contains("json"));
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let name = format!("response-{stamp}.{}", if json { "json" } else { "txt" });
        let Some(workspace) = &self.workspace else {
            return;
        };
        let made = workspace.project.create_scratch(&name).and_then(|path| {
            workspace.project.save_scratch(&name, parsed.body)?;
            Ok(path)
        });
        match made {
            Ok(path) => self.open_tab(&path),
            Err(error) => {
                self.status = t!("shell.scratch.error", error = error).into_owned();
            }
        }
    }

    /// A request that is on its way, or why it did not give a response.
    fn http_message(&self, ui: &mut Ui, parsed: &Parsed<'_>) {
        Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if self.http.job.is_some() {
                        ui.spinner();
                    }
                    if !parsed.name.is_empty() {
                        ui.label(RichText::new(parsed.name).monospace().color(pal().muted));
                    }
                });
                let color = if self.http.job.is_some() {
                    pal().muted
                } else {
                    pal().error
                };
                ui.add(
                    egui::Label::new(RichText::new(parsed.message).monospace().color(color)).wrap(),
                );
            });
    }

    /// `HTTP 200 OK · 142 ms · 188 B · application/json` and the buttons that copy the body,
    /// open it in an editor tab, show its file and search it. In a narrow dock the buttons
    /// go to a row of their own, so that they never cover the facts.
    fn status_row(
        ui: &mut Ui,
        parsed: &Parsed<'_>,
        status: &Status<'_>,
        state: RowState,
        low: bool,
    ) -> Option<RowAction> {
        let mut action = None;
        let buttons = [
            (RowAction::CopyBody, t!("common.copy"), true),
            (
                RowAction::OpenInEditor,
                t!("http.response.open_editor"),
                state.can_edit,
            ),
            (
                RowAction::ShowFile,
                t!("http.response.show_file"),
                state.has_file,
            ),
            (
                RowAction::Search,
                t!("http.response.find"),
                state.can_search,
            ),
        ];
        let row = Frame::new()
            .inner_margin(egui::Margin::symmetric(16, if low { 3 } else { 7 }))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // The buttons keep their room on the right; the facts take what is left and are
                // cut with an ellipsis, so that the two never cover each other.
                let size = egui::vec2(ui.available_width(), 23.0);
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (kind, label, enabled) in buttons.iter().rev() {
                        if ui
                            .add_enabled(*enabled, ActionButton::secondary(label.as_ref()).row())
                            .clicked()
                        {
                            action = Some(*kind);
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(Self::status_facts(parsed, status)).truncate());
                    });
                });
            });
        crate::chrome::bottom_border(ui, row.response.rect, pal().soft_line);
        action
    }

    /// `HTTP 200 OK · 142 ms · 188 B · application/json`, as one line of colored text.
    fn status_facts(parsed: &Parsed<'_>, status: &Status<'_>) -> LayoutJob {
        let mut job = LayoutJob::default();
        let size = 12.5;
        let mut add = |text: &str, color: Color32| {
            let format = TextFormat {
                font_id: mono(size),
                color,
                ..TextFormat::default()
            };
            job.append(text, 0.0, format);
        };
        add(status.line, status_color(status.code));
        for fact in status
            .facts
            .iter()
            .copied()
            .chain(content_type(&parsed.headers))
        {
            add(" · ", pal().muted);
            add(fact, pal().muted);
        }
        job
    }

    /// What stands under the body: the card of a body that is too long to lay out, the path of
    /// its file with the link that opens it, and the notes about what was captured, saved and kept.
    /// One panel holds all of it, so that a low dock gives the body as much room as it can.
    fn response_foot(&mut self, ui: &mut Ui) {
        let Some(info) = self.http.response.info.clone() else {
            Self::notes_panel(ui, self.http.notes.iter());
            return;
        };
        let mut card = None;
        let notes = &self.http.notes;
        let low = ui.available_height() < LOW_DOCK;
        egui::Panel::bottom("http-response-foot")
            .resizable(false)
            .frame(Frame::new())
            .show(ui, |ui| {
                let large = info.preview_only && info.kind == body_file::Kind::Text;
                if large {
                    let shown = (body_file::PREVIEW_LIMIT as u64).min(info.size);
                    card = response_body::large_card(ui, &info, shown, low);
                }
                let band = Frame::new()
                    .fill(pal().terminal)
                    .inner_margin(egui::Margin::symmetric(16, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // The card of a large body has the buttons that open the file already.
                        if !(low && large)
                            && let Some(clicked) = Self::file_row(ui, &info, notes, low)
                        {
                            card = Some(clicked);
                        }
                        if !low || large {
                            Self::note_lines(ui, notes, low);
                        }
                    });
                let _ = band;
            });
        self.apply_card(card, &info);
    }

    /// The notes, a line each; in a low dock all on one line, cut where it does not fit.
    fn note_lines(ui: &mut Ui, notes: &[String], low: bool) {
        if low && notes.len() > 1 {
            let text = RichText::new(notes.join("  ·  ")).monospace().size(11.5);
            ui.add(egui::Label::new(text.color(pal().muted)).truncate());
            return;
        }
        for note in notes {
            let note = RichText::new(note).monospace().size(11.5);
            ui.add(egui::Label::new(note.color(pal().muted)).extend());
        }
    }

    /// The path of the file of the body, and the link that opens it. In a low dock the notes take
    /// the place of the path, which the one about the history has too.
    fn file_row(
        ui: &mut Ui,
        info: &body_file::Info,
        notes: &[String],
        low: bool,
    ) -> Option<response_body::Card> {
        let mut card = None;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link(t!("http.response.open_file")).clicked() {
                    card = Some(if info.kind == body_file::Kind::Text {
                        response_body::Card::OpenInEditor
                    } else {
                        response_body::Card::OpenWithSystem
                    });
                }
                let text = if low && !notes.is_empty() {
                    notes.join("  ·  ")
                } else {
                    info.file.display().to_string()
                };
                let text = RichText::new(text).monospace().size(11.5);
                let label = egui::Label::new(text.color(pal().muted)).truncate();
                if low {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(label);
                    });
                } else {
                    ui.add(label);
                }
            });
        });
        card
    }

    /// The headers, folded under their count.
    fn header_rows(ui: &mut Ui, parsed: &Parsed<'_>, low: bool) {
        if parsed.headers.is_empty() {
            return;
        }
        let title = headers_title(parsed.headers.len());
        let section = Frame::new()
            .inner_margin(egui::Margin::symmetric(12, if low { 1 } else { 4 }))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::CollapsingHeader::new(title)
                    .id_salt("http-response-headers")
                    .show(ui, |ui| {
                        egui::ScrollArea::both()
                            .id_salt("http-response-header-list")
                            .min_scrolled_height(24.0)
                            .max_height(ui.available_height() * if low { 0.3 } else { 0.5 })
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (name, value) in &parsed.headers {
                                    ui.add(egui::Label::new(header_line(name, value)).extend());
                                }
                            });
                    });
            });
        crate::chrome::bottom_border(ui, section.response.rect, pal().soft_line);
    }

    /// The body in rows: only the ones in view are laid out.
    pub(super) fn body_rows(ui: &mut Ui, parsed: &Parsed<'_>, errors: Option<&Errors>) {
        let size = 12.5;
        let json = content_type(&parsed.headers).is_none_or(|kind| kind.contains("json"));
        let lines: Vec<&str> = parsed.body.lines().collect();
        let row = ui.fonts_mut(|fonts| fonts.row_height(&mono(size)));
        let area = egui::ScrollArea::both()
            .id_salt("http-response-body")
            .min_scrolled_height(0.0)
            .auto_shrink([false, false]);
        crate::chrome::show_rows(ui, area, row, lines.len(), |ui, range| {
            ui.add_space(0.0);
            for (at, line) in range.clone().zip(&lines[range]) {
                let job = if json {
                    json_line(line, size)
                } else {
                    plain_line(line, size)
                };
                // The errors of a GraphQL response stand out on a band the width of the view.
                let band = errors
                    .is_some_and(|errors| errors.lines.contains(&at))
                    .then(|| ui.painter().add(egui::Shape::Noop));
                let label = ui.add(egui::Label::new(job).extend());
                if let Some(band) = band {
                    let clip = ui.clip_rect();
                    let rect = egui::Rect::from_x_y_ranges(clip.x_range(), label.rect.y_range());
                    let fill = pal().error.gamma_multiply(0.18);
                    ui.painter()
                        .set(band, egui::Shape::rect_filled(rect, 0.0, fill));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_splits_into_status_headers_and_body() {
        let text = "Make\nHTTP 201 Created · 3 ms · 9 B\n\ncontent-type: application/json; charset=utf-8\nx-a: b\n\n{\n  \"a\": 1\n}";
        let parsed = parse(text);
        let status = parsed.status.expect("a status");
        assert_eq!((status.line, status.code), ("HTTP 201 Created", 201));
        assert_eq!(status.facts, ["3 ms", "9 B"]);
        assert_eq!(parsed.name, "Make");
        assert_eq!(
            parsed.headers,
            [
                ("content-type", "application/json; charset=utf-8"),
                ("x-a", "b")
            ]
        );
        assert_eq!(content_type(&parsed.headers), Some("application/json"));
        assert_eq!(parsed.body, "{\n  \"a\": 1\n}");
    }

    #[test]
    fn a_response_without_headers_keeps_its_body() {
        let parsed = parse("N\nHTTP 204 No Content · 1 ms · 0 B\n\n\n\nbody");
        assert_eq!(parsed.headers.len(), 0);
        assert_eq!(parsed.body, "body");
    }

    #[test]
    fn an_error_has_no_status() {
        let parsed = parse("N\nconnection refused");
        assert_eq!(parsed.status, None);
        assert_eq!(parsed.message, "connection refused");
        let parsed = parse("No request here");
        assert_eq!((parsed.name, parsed.message), ("", "No request here"));
    }

    #[test]
    fn json_tokens_keep_every_character() {
        let line = r#"  "a\"b": [1, -2.5e3, true, null, "x"],"#;
        let job = json_line(line, 12.0);
        assert_eq!(job.text, line);
        assert_eq!(plain_line(line, 12.0).text, line);
        assert_eq!(header_line("a", "b").text, "a: b");
        assert_eq!(string_end(r#""a\"b": 1"#), 6);
    }
}
