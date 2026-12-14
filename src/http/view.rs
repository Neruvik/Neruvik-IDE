//! The response of the last request, drawn in the dock: the status line, the headers
//! folded under it, the body, and the notes about what was captured, saved and kept.

use super::{
    graphql::{self, Errors},
    tabs::Tab,
};
use crate::{App, Color32, Frame, RichText, Ui, pal};
use egui::{FontId, TextFormat, text::LayoutJob};

/// What the buttons of the status row ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    OpenInEditor,
    ShowFile,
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
    name: &'a str,
    status: Option<Status<'a>>,
    headers: Vec<(&'a str, &'a str)>,
    body: &'a str,
    /// The text after the name when it is not a response: a message or an error.
    message: &'a str,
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
                self.tab_strip(ui);
            }
            if tabs && self.http.tab != Tab::Response {
                self.http_tab_content(ui);
            } else {
                self.http_message(ui, &parsed);
            }
            return;
        };
        let action = Self::status_row(ui, text, &parsed, status, self.http.history_file.is_some());
        self.apply_row_action(action, &parsed);
        if tabs {
            self.tab_strip(ui);
        }
        if tabs && self.http.tab != Tab::Response {
            self.http_tab_content(ui);
            return;
        }
        Self::header_rows(ui, &parsed);
        Self::notes_panel(ui, self.http.notes.iter());
        let errors = self.http.graphql_errors.take();
        if let Some(errors) = &errors {
            Self::error_banner(ui, errors);
        }
        Self::body_rows(ui, &parsed, errors.as_ref());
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

    /// `1 GraphQL error: Cannot read field owner`, on a red band above the body.
    fn error_banner(ui: &mut Ui, errors: &Errors) {
        let text = format!(
            "{}: {}",
            crate::i18n::plural("http.graphql.errors", errors.count),
            errors.message
        );
        Frame::new()
            .fill(pal().error.gamma_multiply(0.18))
            .inner_margin(egui::Margin::symmetric(16, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = RichText::new(text).monospace().size(12.5).strong();
                ui.add(egui::Label::new(text.color(pal().error)).truncate());
            });
    }

    /// Opens the body in a scratch tab, or the file of the history in a tab.
    pub(super) fn apply_row_action(&mut self, action: Option<RowAction>, parsed: &Parsed<'_>) {
        match action {
            Some(RowAction::OpenInEditor) => {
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
            Some(RowAction::ShowFile) => {
                if let Some(file) = self.http.history_file.clone() {
                    self.open_tab(&file);
                }
            }
            None => {}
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

    /// `HTTP 200 OK · 142 ms · 188 B · application/json` and the buttons that copy the
    /// response, open it in an editor tab and show the file of the history.
    fn status_row(
        ui: &mut Ui,
        text: &str,
        parsed: &Parsed<'_>,
        status: &Status<'_>,
        has_file: bool,
    ) -> Option<RowAction> {
        let mut action = None;
        let row = Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let size = 12.5;
                    let line = RichText::new(status.line).monospace().size(size).strong();
                    ui.label(line.color(status_color(status.code)));
                    let kind = content_type(&parsed.headers);
                    for fact in status.facts.iter().copied().chain(kind) {
                        let separator = RichText::new("·").monospace().size(size);
                        ui.label(separator.color(pal().muted));
                        ui.label(
                            RichText::new(fact)
                                .monospace()
                                .size(size)
                                .color(pal().muted),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                has_file,
                                crate::theme::compact(t!("http.response.show_file")),
                            )
                            .clicked()
                        {
                            action = Some(RowAction::ShowFile);
                        }
                        if ui
                            .add(crate::theme::compact(t!("http.response.open_editor")))
                            .clicked()
                        {
                            action = Some(RowAction::OpenInEditor);
                        }
                        if ui.add(crate::theme::compact(t!("common.copy"))).clicked() {
                            ui.ctx().copy_text(text.to_owned());
                        }
                    });
                });
            });
        crate::chrome::bottom_border(ui, row.response.rect, pal().soft_line);
        action
    }

    /// The headers, folded under their count.
    fn header_rows(ui: &mut Ui, parsed: &Parsed<'_>) {
        if parsed.headers.is_empty() {
            return;
        }
        let title = headers_title(parsed.headers.len());
        let section = Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::CollapsingHeader::new(title)
                    .id_salt("http-response-headers")
                    .show(ui, |ui| {
                        egui::ScrollArea::both()
                            .id_salt("http-response-header-list")
                            .max_height(ui.available_height() * 0.5)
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
    fn body_rows(ui: &mut Ui, parsed: &Parsed<'_>, errors: Option<&Errors>) {
        let size = 12.5;
        let json = content_type(&parsed.headers).is_none_or(|kind| kind.contains("json"));
        let lines: Vec<&str> = parsed.body.lines().collect();
        let row = ui.fonts_mut(|fonts| fonts.row_height(&mono(size)));
        egui::ScrollArea::both()
            .id_salt("http-response-body")
            .min_scrolled_height(0.0)
            .auto_shrink([false, false])
            .show_rows(ui, row, lines.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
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
                        let rect =
                            egui::Rect::from_x_y_ranges(clip.x_range(), label.rect.y_range());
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
