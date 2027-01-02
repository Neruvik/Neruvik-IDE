//! The response of the last request, drawn in the dock: the body, and the notes about what was
//! captured and saved. What stands above it is in `head.rs`.

use super::{
    body_file,
    graphql::{self, Errors},
    head::{Facts, PageButton},
    response_body,
    tabs::Tab,
};
use crate::badge::{Badge, Tone};
use crate::empty_state::EmptyState;
use crate::message::Message;
use crate::tabs;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, Frame, RichText, Ui, pal};
use egui::{FontId, TextFormat, text::LayoutJob};

/// What the buttons beside the pages do with the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    OpenInEditor,
    CopyBody,
    Search,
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

fn status_tone(code: u16) -> Tone {
    match code {
        200..=299 => Tone::Success,
        500.. => Tone::Error,
        _ => Tone::Warning,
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

/// The headers of a response, one below the other.
pub(super) fn header_lines(ui: &mut Ui, headers: &[(impl AsRef<str>, impl AsRef<str>)]) {
    Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 0))
        .show(ui, |ui| {
            for (name, value) in headers {
                ui.add(egui::Label::new(header_line(name.as_ref(), value.as_ref())).extend());
            }
        });
}

/// A header as one label: its name in blue, then its value.
pub(super) fn header_line(name: &str, value: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (text, color) in [
        (format!("{name}: "), pal().blue),
        (value.to_owned(), pal().ink),
    ] {
        let format = TextFormat {
            font_id: mono(text::SMALL),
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
pub(super) const ROW_INDENT: f32 = 16.0;

/// One line of a JSON body: keys, strings, numbers and words in their own colors. Its first token
/// is set in by `indent`.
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

impl Parsed<'_> {
    /// `200 OK`, with the time, the size and the kind of the body. None without a status.
    pub(super) fn state(&self) -> Option<Facts> {
        let status = self.status.as_ref()?;
        let mut more: Vec<String> = status.facts.iter().map(|fact| (*fact).to_owned()).collect();
        if let Some(kind) = content_type(&self.headers) {
            let name = match response_body::format_name(kind) {
                "" if kind.contains("json") => "JSON",
                "" => kind,
                name => name,
            };
            more.push(name.to_owned());
        }
        let line = status.line.strip_prefix("HTTP ").unwrap_or(status.line);
        Some(Facts {
            lead: line.to_owned(),
            tone: status_tone(status.code),
            more,
        })
    }

    fn owned_headers(&self) -> Vec<(String, String)> {
        let owned = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        self.headers.iter().map(owned).collect()
    }
}

/// The space above the first line of a body.
pub(super) const ABOVE: f32 = 4.0;

/// How wide the numbers of the lines are, with the space around them.
pub(super) fn gutter(ui: &Ui, lines: usize) -> f32 {
    let digits = lines.max(10).ilog10() + 1;
    let digit = ui.fonts_mut(|fonts| fonts.glyph_width(&mono(text::SMALL), '0'));
    12.0 + digit * digits as f32 + 14.0
}

/// Paints the number of the line `at`, counted from zero, left of the text in `row`.
pub(super) fn line_number(ui: &Ui, at: usize, row: egui::Rect, gutter: f32) {
    ui.painter().text(
        egui::pos2(ui.max_rect().left() + gutter - 14.0, row.center().y),
        egui::Align2::RIGHT_CENTER,
        at + 1,
        mono(text::SMALL),
        pal().muted,
    );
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
        self.http.low = ui.available_height() < LOW_DOCK;
        self.http_facts_row(ui);
        if self.http.socket.is_some() {
            self.socket_response(ui, text);
            return;
        }
        if self.http.stream.is_some() {
            self.stream_response(ui, text);
            return;
        }
        if text.is_empty() {
            EmptyState::new(MenuIcon::Cloud, t!("dock.http.none"))
                .about(t!("dock.http.empty"))
                .show(ui);
            return;
        }
        let parsed = parse(text);
        if parsed.status.is_none() && !self.http.has_tabs() {
            self.http_message(ui, &parsed);
            return;
        }
        let buttons = if parsed.status.is_some() {
            let info = self.http.response.info.as_ref();
            let text = info.is_none_or(|info| info.kind == body_file::Kind::Text);
            PageButton::of_body(text, text)
        } else {
            Vec::new()
        };
        let headers = parsed.owned_headers();
        let (page, pressed) = self.http_pages(ui, headers.len(), true, &buttons);
        let ctx = ui.ctx().clone();
        self.http_does(&ctx, pressed, text);
        tabs::panel(ui, page, |ui| {
            if self.http.tab != Tab::Response {
                self.http_tab_content(ui, &headers);
            } else if parsed.status.is_some() {
                self.response_page(ui, &parsed);
            } else {
                self.http_message(ui, &parsed);
            }
        });
    }

    /// The body of the response, with what was wrong with it above and the notes below.
    fn response_page(&mut self, ui: &mut Ui, parsed: &Parsed<'_>) {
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
                    let note = RichText::new(note).monospace().size(text::SMALL);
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

    /// Copies or searches the body, or opens it in a tab.
    pub(super) fn apply_row_action(
        &mut self,
        ctx: &egui::Context,
        action: RowAction,
        parsed: &Parsed<'_>,
    ) {
        match (action, self.http.response.info.clone()) {
            (RowAction::Search, _) => self.http.response.find.toggle(),
            (RowAction::CopyBody, _) => self.copy_response_body(ctx, parsed),
            (RowAction::OpenInEditor, Some(info)) => self.open_response_file(&info),
            (RowAction::OpenInEditor, None) => self.open_body_as_scratch(parsed),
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

    /// What stands under the body: the card of a body that is too long to lay out, and the notes
    /// about what was captured and saved.
    fn response_foot(&mut self, ui: &mut Ui) {
        Self::notes_panel(ui, self.http.notes.iter());
        let large =
            |info: &body_file::Info| info.preview_only && info.kind == body_file::Kind::Text;
        let Some(info) = self.http.response.info.clone().filter(large) else {
            return;
        };
        let low = self.http.low;
        let card = egui::Panel::bottom("http-response-foot")
            .resizable(false)
            .frame(Frame::new())
            .show(ui, |ui| {
                let shown = (body_file::PREVIEW_LIMIT as u64).min(info.size);
                response_body::large_card(ui, &info, shown, low)
            })
            .inner;
        self.apply_card(card, &info);
    }

    /// The body in rows: only the ones in view are laid out.
    pub(super) fn body_rows(ui: &mut Ui, parsed: &Parsed<'_>, errors: Option<&Errors>) {
        let size = text::SMALL;
        let json = content_type(&parsed.headers).is_none_or(|kind| kind.contains("json"));
        let lines: Vec<&str> = parsed.body.lines().collect();
        let row = ui.fonts_mut(|fonts| fonts.row_height(&mono(size)));
        let area = egui::ScrollArea::both()
            .id_salt("http-response-body")
            .min_scrolled_height(0.0)
            .auto_shrink([false, false]);
        ui.add_space(ABOVE);
        let gutter = gutter(ui, lines.len());
        crate::chrome::show_rows(ui, area, row, lines.len(), |ui, range| {
            ui.add_space(0.0);
            for (at, line) in range.clone().zip(&lines[range]) {
                let job = if json {
                    json_line_indented(line, size, gutter)
                } else {
                    plain_line_indented(line, size, gutter)
                };
                // The errors of a GraphQL response stand out on a band the width of the view.
                let band = errors
                    .is_some_and(|errors| errors.lines.contains(&at))
                    .then(|| ui.painter().add(egui::Shape::Noop));
                let label = ui.add(egui::Label::new(job).extend());
                line_number(ui, at, label.rect, gutter);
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
        let job = json_line_indented(line, 12.0, 0.0);
        assert_eq!(job.text, line);
        assert_eq!(plain_line_indented(line, 12.0, 0.0).text, line);
        assert_eq!(header_line("a", "b").text, "a: b");
        assert_eq!(string_end(r#""a\"b": 1"#), 6);
    }
}
