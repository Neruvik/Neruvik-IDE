//! The body of the response in the dock: text colored by the type of its file, a preview of an
//! image, a card for a file or a long body, and the search in what is shown.

use super::{
    body_file::{self, Info, Kind},
    graphql::Errors,
    system,
    view::{ABOVE, Parsed, gutter, json_line_indented, line_number, mono, plain_line_indented},
};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, IconButton};
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, Frame, RichText, Ui, pal};
use egui::{ColorImage, TextureHandle, text::LayoutJob};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
};

/// Decoding the picture of a response takes at most this many bytes.
const PICTURE_MEMORY: u64 = 512 * 1024 * 1024;

/// The body is copied to the clipboard up to this many bytes; a larger one copies its path.
const COPY_LIMIT: u64 = body_file::MEMORY_LIMIT as u64;

/// What the cards under and next to the body ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Card {
    OpenInEditor,
    Reveal,
    OpenWithSystem,
}

/// The search field above the body.
#[derive(Default)]
pub(super) struct Find {
    pub(super) open: bool,
    query: String,
    /// Which match the view is on.
    current: usize,
    /// Scroll to the current match on the next frame.
    jump: bool,
    /// Put the cursor into the field on the next frame.
    focus: bool,
}

impl Find {
    /// Opens or closes the field.
    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
        self.focus = self.open;
    }
}

enum Picture {
    Loading(Receiver<Result<(ColorImage, [u32; 2]), String>>),
    Ready(TextureHandle, [u32; 2]),
    Failed(String),
}

/// What the dock keeps for the body of the response it shows.
#[derive(Default)]
pub(super) struct Shown {
    /// The file of the body, and how it is shown; none for a response with no file.
    pub(super) info: Option<Info>,
    /// The lines of a body that is neither JSON nor plain, colored once for each palette:
    /// the palette's id comes first.
    colored: Option<(&'static str, Vec<LayoutJob>)>,
    picture: Option<(PathBuf, Picture)>,
    pub(super) find: Find,
}

impl Shown {
    pub(super) fn new(info: Option<Info>) -> Self {
        Self {
            info,
            ..Self::default()
        }
    }
}

/// How a text body is colored.
enum Style {
    Json,
    Plain,
    Grammar,
}

fn style_of(file: &Path) -> Style {
    match file
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("json") => Style::Json,
        None | Some("txt" | "bin" | "csv") => Style::Plain,
        Some(_) => Style::Grammar,
    }
}

/// `PNG`, `JPEG`, `GIF` or `WebP`, by the media type.
pub(super) fn format_name(mime: &str) -> &'static str {
    match mime {
        "image/png" => "PNG",
        "image/jpeg" => "JPEG",
        "image/gif" => "GIF",
        "image/webp" => "WebP",
        _ => "",
    }
}

/// The lines that contain `query`, ignoring case.
fn matching_lines(lines: &[&str], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return Vec::new();
    }
    let query = query.to_lowercase();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.to_lowercase().contains(&query))
        .map(|(at, _)| at)
        .collect()
}

/// What the rows of a body are drawn with.
struct Rows<'a> {
    lines: &'a [&'a str],
    style: &'a Style,
    colored: Option<&'a [LayoutJob]>,
    errors: Option<&'a Errors>,
    /// The lines that match the search, and the one the view is on.
    marks: &'a [usize],
    current: Option<usize>,
    /// Where to scroll to.
    offset: Option<f32>,
}

impl App {
    /// The root of the project, where the files of the history are relative to.
    fn project_root(&self) -> Option<PathBuf> {
        self.workspace
            .as_ref()
            .map(|workspace| workspace.root().to_path_buf())
    }

    /// The body of the response: from its file when it has one, otherwise as the dock keeps it.
    pub(super) fn response_body_section(
        &mut self,
        ui: &mut Ui,
        parsed: &Parsed<'_>,
        errors: Option<&Errors>,
    ) {
        let Some(info) = self.http.response.info.clone() else {
            Self::body_rows(ui, parsed, errors);
            return;
        };
        if info.limit_hit {
            limit_message(ui, &info, self.http.low);
        }
        let card = match info.kind {
            Kind::Image => self.picture_card(ui, &info),
            Kind::Binary => file_card(ui, &info),
            Kind::Text => self.text_body(ui, &info, parsed, errors),
        };
        self.apply_card(card, &info);
    }

    fn text_body(
        &mut self,
        ui: &mut Ui,
        info: &Info,
        parsed: &Parsed<'_>,
        errors: Option<&Errors>,
    ) -> Option<Card> {
        let lines: Vec<&str> = parsed.body.lines().collect();
        let marks = self.search_bar(ui, &lines);
        let style = style_of(&info.file);
        let palette = pal().id;
        let current = |(colored_in, _): &(&str, Vec<LayoutJob>)| *colored_in == palette;
        if matches!(style, Style::Grammar)
            && !self.http.response.colored.as_ref().is_some_and(current)
        {
            let lines = self.color_body(&info.file, parsed.body);
            self.http.response.colored = Some((palette, lines));
        }
        let find = &mut self.http.response.find;
        let current = marks.get(find.current).copied();
        let offset = std::mem::take(&mut find.jump)
            .then_some(current)
            .flatten()
            .map(|line| line.saturating_sub(2) as f32);
        let rows = Rows {
            lines: &lines,
            style: &style,
            colored: self
                .http
                .response
                .colored
                .as_ref()
                .map(|(_, lines)| lines.as_slice()),
            errors,
            marks: &marks,
            current,
            offset,
        };
        draw_rows(ui, &rows);
        None
    }

    /// The body colored by the grammar the editor has for the extension of its file.
    fn color_body(&self, file: &Path, text: &str) -> Vec<LayoutJob> {
        let syntax = crate::ui::editor::syntax_for(&self.syntax, file);
        let theme = &self.themes.themes["base16-ocean.dark"];
        crate::ui::colored_lines(text, (syntax, &self.syntax, theme), (12.5, 16.0))
    }

    /// The field that searches the body, with the number of matches and the buttons that go to
    /// the next and the previous one; the lines that match.
    fn search_bar(&mut self, ui: &mut Ui, lines: &[&str]) -> Vec<usize> {
        let find = &mut self.http.response.find;
        if !find.open {
            return Vec::new();
        }
        let before = find.query.clone();
        let mut marks = matching_lines(lines, &before);
        let count = marks.len();
        let (mut step, mut close) = (0_isize, false);
        let band = Frame::new()
            .fill(pal().rail)
            .inner_margin(egui::Margin::symmetric(16, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let field = TextField::search(&mut find.query)
                        .hint(t!("http.response.find.hint"))
                        .toolbar()
                        .width(240.0);
                    let field = ui.add(field);
                    if std::mem::take(&mut find.focus) {
                        field.request_focus();
                    }
                    let entered =
                        field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if entered {
                        step = if ui.input(|i| i.modifiers.shift) {
                            -1
                        } else {
                            1
                        };
                        field.request_focus();
                    }
                    let label = if find.query.is_empty() {
                        String::new()
                    } else if count == 0 {
                        t!("http.response.find.none").into_owned()
                    } else {
                        format!("{} / {count}", find.current.min(count - 1) + 1)
                    };
                    ui.label(RichText::new(label).size(text::SMALL).color(pal().muted));
                    if ui
                        .add(
                            IconButton::new(MenuIcon::ArrowUp, t!("http.response.find.previous"))
                                .row()
                                .enabled(count > 0),
                        )
                        .clicked()
                    {
                        step = -1;
                    }
                    if ui
                        .add(
                            IconButton::new(MenuIcon::ArrowDown, t!("http.response.find.next"))
                                .row()
                                .enabled(count > 0),
                        )
                        .clicked()
                    {
                        step = 1;
                    }
                    if ui
                        .add(ActionButton::secondary(t!("common.close")).row())
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        crate::chrome::bottom_border(ui, band.response.rect, pal().soft_line);
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && ui.memory(|m| m.focused().is_some()) {
            close = true;
        }
        if find.query != before {
            find.current = 0;
            find.jump = true;
            marks = matching_lines(lines, &find.query);
        }
        if count > 0 && step != 0 {
            let at = isize::try_from(find.current.min(count - 1)).unwrap_or(0) + step;
            let count = isize::try_from(count).unwrap_or(1);
            find.current = usize::try_from(at.rem_euclid(count)).unwrap_or(0);
            find.jump = true;
        }
        if close {
            find.open = false;
        }
        marks
    }

    /// An image next to its facts; the picture is decoded off the interface thread.
    fn picture_card(&mut self, ui: &mut Ui, info: &Info) -> Option<Card> {
        let root = self.project_root()?;
        let path = root.join(&info.file);
        let current = self
            .http
            .response
            .picture
            .as_ref()
            .is_some_and(|(known, _)| *known == path);
        if !current {
            let (sender, receiver) = mpsc::channel();
            let source = path.clone();
            std::thread::spawn(move || {
                let _ = sender.send(crate::picture::decode(&source, PICTURE_MEMORY));
            });
            self.http.response.picture = Some((path, Picture::Loading(receiver)));
        }
        let ctx = ui.ctx().clone();
        if let Some((_, picture)) = self.http.response.picture.as_mut()
            && let Picture::Loading(receiver) = picture
        {
            match receiver.try_recv() {
                Ok(Ok((image, size))) => {
                    let texture = ctx.load_texture(
                        "http-response-image",
                        image,
                        egui::TextureOptions::default(),
                    );
                    *picture = Picture::Ready(texture, size);
                }
                Ok(Err(error)) => *picture = Picture::Failed(error),
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint(),
                Err(mpsc::TryRecvError::Disconnected) => {
                    *picture = Picture::Failed(String::new());
                }
            }
        }
        let picture = self
            .http
            .response
            .picture
            .as_ref()
            .map(|(_, picture)| picture);
        draw_picture(ui, info, picture)
    }

    /// Does what a button of a card asked for.
    pub(super) fn apply_card(&mut self, card: Option<Card>, info: &Info) {
        let Some(root) = self.project_root() else {
            return;
        };
        match card {
            Some(Card::OpenInEditor) => self.open_response_file(info),
            Some(Card::Reveal) => {
                if let Err(error) = system::reveal(&root.join(&info.file)) {
                    self.status = t!("http.response.reveal_failed", error = error).into_owned();
                }
            }
            Some(Card::OpenWithSystem) => {
                if let Err(error) = system::open(&root.join(&info.file)) {
                    self.status = t!("http.response.reveal_failed", error = error).into_owned();
                }
            }
            None => {}
        }
    }

    /// Opens the file of the body in an editor tab. The editor holds a file of a limited size, so
    /// from a larger body only the start is opened, in a scratch file, and the status says so.
    pub(super) fn open_response_file(&mut self, info: &Info) {
        let Some(root) = self.project_root() else {
            return;
        };
        if info.size <= crate::MAX_FILE {
            self.open_tab(&info.file);
            return;
        }
        let start = body_file::read_start(&root.join(&info.file), crate::MAX_FILE);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let extension = info
            .file
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("txt");
        let made = start.and_then(|text| {
            let workspace = self
                .workspace
                .as_ref()
                .ok_or_else(|| std::io::Error::other("no project"))?;
            // Two clicks in the same second get two files.
            let mut made = Err(std::io::Error::other("no name"));
            for n in 0..100 {
                let suffix = if n == 0 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                let name = format!("response-{stamp}{suffix}.{extension}");
                made = workspace
                    .project
                    .create_scratch(&name)
                    .map(|path| (path, name));
                if made.as_ref().is_ok()
                    || made
                        .as_ref()
                        .is_err_and(|e| e.kind() != std::io::ErrorKind::AlreadyExists)
                {
                    break;
                }
            }
            let (path, name) = made?;
            workspace.project.save_scratch(&name, &text)?;
            Ok(path)
        });
        match made {
            Ok(path) => {
                self.open_tab(&path);
                self.status = t!(
                    "http.response.opened_start",
                    size = body_file::size_text(crate::MAX_FILE),
                    path = info.file.display()
                )
                .into_owned();
            }
            Err(error) => self.status = t!("shell.scratch.error", error = error).into_owned(),
        }
    }

    /// Puts the body on the clipboard; for a body too long for that, its path.
    pub(super) fn copy_response_body(&mut self, ctx: &egui::Context, parsed: &Parsed<'_>) {
        let Some(info) = self.http.response.info.clone() else {
            ctx.copy_text(parsed.body.to_owned());
            return;
        };
        let Some(root) = self.project_root() else {
            return;
        };
        let path = root.join(&info.file);
        if info.kind == Kind::Text && info.size <= COPY_LIMIT {
            match std::fs::read(&path) {
                Ok(data) => ctx.copy_text(String::from_utf8_lossy(&data).into_owned()),
                Err(error) => self.status = error.to_string(),
            }
        } else {
            ctx.copy_text(path.display().to_string());
            self.status = t!("http.response.copied_path").into_owned();
        }
    }
}

/// Only the start of the body is there. In a low dock it keeps to one line.
fn limit_message(ui: &mut Ui, info: &Info, low: bool) {
    let text = t!(
        "http.response.limit_hit",
        size = body_file::size_text(info.size)
    );
    super::view::framed(ui, |ui| {
        if low {
            let badge = Badge::new(text, Tone::Warning);
            ui.add(badge.widest(ui.available_width()));
        } else {
            Message::warning(text).show(ui);
        }
    });
}

/// The card under the start of a body that is too long to lay out: what is shown on the left,
/// the buttons on the right, or below when the dock is narrow. In a low dock it keeps to one line
/// of text.
pub(super) fn large_card(ui: &mut Ui, info: &Info, shown: u64, low: bool) -> Option<Card> {
    let mut card = None;
    if low {
        // One row: the title, cut where it does not fit, and the buttons.
        Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 4))
            .show(ui, |ui| {
                let size = egui::vec2(ui.available_width(), 23.0);
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    card = large_buttons(ui, true);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let title = t!(
                            "http.response.large.title",
                            size = body_file::size_text(info.size),
                            shown = body_file::size_text(shown)
                        );
                        let title = RichText::new(title).strong().size(text::SMALL);
                        ui.add(egui::Label::new(title).truncate());
                    });
                });
            });
        return card;
    }
    Frame::new()
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            crate::card::Card::new().dense().show(ui, |ui| {
                let wide = ui.available_width() > NARROW_CARD;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| large_text(ui, info, shown, low));
                    if wide {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            card = large_buttons(ui, true);
                        });
                    }
                });
                if !wide {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| card = large_buttons(ui, false));
                }
            });
        });
    card
}

/// Below this width the buttons of the large-body card go under its text.
const NARROW_CARD: f32 = 640.0;

fn large_text(ui: &mut Ui, info: &Info, shown: u64, low: bool) {
    let title = t!(
        "http.response.large.title",
        size = body_file::size_text(info.size),
        shown = body_file::size_text(shown)
    );
    ui.label(RichText::new(title).strong().size(text::BODY));
    if !low {
        ui.label(
            RichText::new(t!("http.response.large.note"))
                .size(text::SMALL)
                .color(pal().muted),
        );
    }
}

/// The buttons of the large-body card; right to left they are added in reverse.
fn large_buttons(ui: &mut Ui, reversed: bool) -> Option<Card> {
    let mut card = None;
    let open = |ui: &mut Ui, card: &mut Option<Card>| {
        let button = ActionButton::primary(t!("http.response.large.open")).row();
        if ui.add(button).clicked() {
            *card = Some(Card::OpenInEditor);
        }
    };
    let reveal = |ui: &mut Ui, card: &mut Option<Card>| {
        if ui
            .add(ActionButton::secondary(t!("http.response.large.reveal")).row())
            .clicked()
        {
            *card = Some(Card::Reveal);
        }
    };
    if reversed {
        reveal(ui, &mut card);
        open(ui, &mut card);
    } else {
        open(ui, &mut card);
        reveal(ui, &mut card);
    }
    card
}

/// A file that is not text and not a picture the view can draw.
fn file_card(ui: &mut Ui, info: &Info) -> Option<Card> {
    let mut card = None;
    Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = t!(
                "http.response.binary.title",
                size = body_file::size_text(info.size)
            );
            ui.label(RichText::new(title).strong().size(text::BODY));
            let kind = if info.mime.is_empty() {
                t!("http.response.binary.unknown").into_owned()
            } else {
                info.mime.clone()
            };
            ui.label(
                RichText::new(kind)
                    .monospace()
                    .size(text::SMALL)
                    .color(pal().muted),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| card = card_buttons(ui, false));
        });
    card
}

fn card_buttons(ui: &mut Ui, editor: bool) -> Option<Card> {
    let mut card = None;
    if editor
        && ui
            .add(ActionButton::secondary(t!("http.response.open_editor")).row())
            .clicked()
    {
        card = Some(Card::OpenInEditor);
    }
    if ui
        .add(ActionButton::secondary(t!("http.response.open_system")).row())
        .clicked()
    {
        card = Some(Card::OpenWithSystem);
    }
    if ui
        .add(ActionButton::secondary(t!("http.response.show_file")).row())
        .clicked()
    {
        card = Some(Card::Reveal);
    }
    card
}

/// The picture on the left, its name, format, size and buttons on the right.
fn draw_picture(ui: &mut Ui, info: &Info, picture: Option<&Picture>) -> Option<Card> {
    let mut card = None;
    let height = (ui.available_height() - 24.0).clamp(96.0, 200.0);
    egui::ScrollArea::vertical()
        .id_salt("http-response-picture")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 20.0;
                        let boxed = egui::vec2(360.0, height);
                        match picture {
                            Some(Picture::Ready(texture, _)) => {
                                let scale = (boxed.x / texture.resolution_vec2().x)
                                    .min(boxed.y / texture.resolution_vec2().y)
                                    .min(1.0);
                                ui.add(
                                    egui::Image::new(texture)
                                        .fit_to_exact_size(texture.resolution_vec2() * scale),
                                );
                            }
                            Some(Picture::Failed(error)) => {
                                let text = t!("http.response.image_failed", error = error);
                                ui.vertical(|ui| {
                                    ui.set_width(boxed.x);
                                    Message::error(text).show(ui);
                                });
                            }
                            _ => {
                                ui.add_sized(boxed, egui::Spinner::new());
                            }
                        }
                        ui.vertical(|ui| {
                            let name = info.file.file_name().map_or_else(String::new, |name| {
                                name.to_string_lossy().into_owned()
                            });
                            ui.label(RichText::new(name).strong().size(text::BODY));
                            let mut facts = vec![format_name(&info.mime).to_owned()];
                            if let Some(Picture::Ready(_, [width, height])) = picture {
                                facts.push(format!("{width} × {height} px"));
                            }
                            facts.retain(|fact| !fact.is_empty());
                            ui.label(
                                RichText::new(facts.join(" · "))
                                    .size(text::SMALL)
                                    .color(pal().muted),
                            );
                            ui.label(
                                RichText::new(body_file::size_text(info.size))
                                    .size(text::SMALL)
                                    .color(pal().muted),
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| card = card_buttons(ui, false));
                        });
                    });
                });
        });
    card
}

/// The rows in view, with the bands of the errors and of the matches of the search.
fn draw_rows(ui: &mut Ui, rows: &Rows<'_>) {
    let size = text::SMALL;
    let height = ui.fonts_mut(|fonts| fonts.row_height(&mono(size)));
    let mut area = egui::ScrollArea::both()
        .id_salt("http-response-body")
        .min_scrolled_height(0.0)
        .auto_shrink([false, false]);
    if let Some(line) = rows.offset {
        area = area.vertical_scroll_offset(line * height);
    }
    ui.add_space(ABOVE);
    let gutter = gutter(ui, rows.lines.len());
    crate::chrome::show_rows(ui, area, height, rows.lines.len(), |ui, range| {
        for (at, line) in range.clone().zip(&rows.lines[range]) {
            let job = match (rows.style, rows.colored.and_then(|jobs| jobs.get(at))) {
                (Style::Json, _) => json_line_indented(line, size, gutter),
                (Style::Grammar, Some(job)) => indented(job, gutter),
                _ => plain_line_indented(line, size, gutter),
            };
            let band = band_color(rows, at);
            let shape = band.map(|_| ui.painter().add(egui::Shape::Noop));
            let label = ui.add(egui::Label::new(job).extend());
            line_number(ui, at, label.rect, gutter);
            if let (Some(shape), Some(fill)) = (shape, band) {
                let rect =
                    egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), label.rect.y_range());
                ui.painter()
                    .set(shape, egui::Shape::rect_filled(rect, 0.0, fill));
            }
        }
    });
}

/// A colored line, set in by `indent`.
fn indented(job: &LayoutJob, indent: f32) -> LayoutJob {
    let mut job = job.clone();
    if let Some(first) = job.sections.first_mut() {
        first.leading_space = indent;
    }
    job
}

fn band_color(rows: &Rows<'_>, at: usize) -> Option<Color32> {
    if rows.current == Some(at) {
        Some(pal().amber.gamma_multiply(0.4))
    } else if rows.marks.contains(&at) {
        Some(pal().amber.gamma_multiply(0.18))
    } else if rows.errors.is_some_and(|errors| errors.lines.contains(&at)) {
        Some(pal().error.gamma_multiply(0.18))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_of_the_file_chooses_how_the_body_is_colored() {
        assert!(matches!(
            style_of(Path::new("a/response.json")),
            Style::Json
        ));
        assert!(matches!(
            style_of(Path::new("response.xml")),
            Style::Grammar
        ));
        assert!(matches!(
            style_of(Path::new("response.html")),
            Style::Grammar
        ));
        assert!(matches!(style_of(Path::new("response.txt")), Style::Plain));
        assert!(matches!(style_of(Path::new("response")), Style::Plain));
    }

    #[test]
    fn a_markdown_body_is_colored_like_a_file() {
        let app = App::new(&egui::Context::default(), None);
        let text = "# Head\n\nSome `code`.\n\n```rust\nfn a() {}\n```\n";
        let lines = app.color_body(Path::new("response.md"), text);
        let shown: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(shown, text.lines().collect::<Vec<_>>());
        let color = |line: usize, section: usize| lines[line].sections[section].format.color;
        assert_ne!(color(0, 0), color(2, 0), "the heading");
        assert_ne!(color(2, 0), color(2, 1), "the code in the line");
        assert!(lines[5].sections.len() > 1, "the code of the block");
    }

    #[test]
    fn the_search_ignores_case_and_finds_lines() {
        let lines = [
            "{",
            "  \"Name\": \"neruvik\",",
            "  \"other\": 1",
            "  \"nAmE2\": 2",
            "}",
        ];
        assert_eq!(matching_lines(&lines, "name"), vec![1, 3]);
        assert_eq!(matching_lines(&lines, ""), Vec::<usize>::new());
        assert_eq!(matching_lines(&lines, "zzz"), Vec::<usize>::new());
    }

    /// The lines `draw_rows` paints in a view of this height, each with the place of its top.
    fn painted(height: f32, offset: Option<f32>) -> Vec<(String, f32)> {
        use crate::RunUiQuiet as _;
        let ctx = egui::Context::default();
        let _app = App::new(&ctx, None);
        let body: Vec<String> = (0..500).map(|n| format!("line {n}")).collect();
        let lines: Vec<&str> = body.iter().map(String::as_str).collect();
        let mut painted = Vec::new();
        for _ in 0..3 {
            let size = egui::vec2(700.0, height);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..egui::RawInput::default()
            };
            let output = ctx.run_ui_quiet(input, |ui| {
                assert!(ui.spacing().item_spacing.y > 0.0, "rows ignore the spacing");
                let rows = Rows {
                    lines: &lines,
                    style: &Style::Plain,
                    colored: None,
                    errors: None,
                    marks: &[],
                    current: None,
                    offset,
                };
                draw_rows(ui, &rows);
            });
            painted = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos.y)),
                    _ => None,
                })
                // Without the numbers of the lines.
                .filter(|(text, _)| text.starts_with("line"))
                .collect();
        }
        painted
    }

    #[test]
    fn the_rows_fill_a_view_of_any_height() {
        for height in [120.0, 400.0, 900.0] {
            let painted = painted(height, None);
            let step = painted[1].1 - painted[0].1;
            let bottom = painted.last().expect("rows").1 + step;
            assert!(bottom >= height, "{height}: the rows end at {bottom}");
        }
    }

    #[test]
    fn a_jump_puts_the_line_at_the_top() {
        let painted = painted(400.0, Some(300.0));
        let (line, top) = &painted[0];
        assert_eq!(line, "line 300");
        assert!((top - ABOVE).abs() < 1.0, "{top}");
    }
}
