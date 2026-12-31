//! The blocks of a rendered Markdown file. Those in view are laid out first and the others over
//! the next frames, and an edit lays out again only the ones it changed, so a long file costs no
//! more than a short one.

#[cfg(test)]
mod scroll_tests;
mod scrolling;

use super::pictures::{self, Files, Pictures};
use super::rich::{self, Content, Image, Paragraph};
use crate::button::IconButton;
use crate::documentation::{self, Part};
use crate::grammars::grammar;
use crate::panes::PaneId;
use crate::theme::{radius, text as size};
use crate::ui::menu_icons::MenuIcon;
use crate::{Ui, pal};
use egui::text::LayoutJob;
use egui::{FontId, Rect, TextBuffer, TextFormat, TextStyle};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};
use scrolling::{Anchor, Height, View};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

/// The room between two blocks, as the viewer leaves it between paragraphs.
const GAP: f32 = 17.0;

/// The width and height of the button that copies code.
const COPY_SIZE: f32 = 18.0;

/// The room between the parts of a block.
const SPACING: f32 = 6.0;

/// How much of the text out of view is laid out in a frame, in bytes. It takes a few
/// milliseconds, and half a second for the largest files.
const MEASURED_PER_FRAME: usize = 16 * 1024;

/// The height of the bar above code that has a title.
const CODE_BAR: f32 = 30.0;

/// What can be done with the code in a text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum CodeUse {
    /// Copy it, with a button in its corner.
    #[default]
    Copy,
    /// Copy it or put it into the open file, in a bar that names its language or its file.
    /// Without an open file, `insert` is false.
    Titled { insert: bool },
}

/// A text made ready to be drawn, for as long as it stays the same.
#[derive(Default)]
pub(crate) struct Prepared {
    text: String,
    blocks: Vec<Block>,
    look: Look,
    /// What each pane shows.
    views: Vec<View>,
    pictures: Pictures,
    code_use: CodeUse,
    /// Code that is to be put into the open file.
    taken: Rc<RefCell<Option<String>>>,
}

/// What the height of a block and the colors of its code depend on, other than the width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    palette: &'static str,
    text_size: f32,
    code_size: f32,
    pixels_per_point: f32,
}

/// The grammars and the theme that code is colored with.
pub(super) struct Colors<'a> {
    pub(super) syntax: &'a SyntaxSet,
    pub(super) theme: &'a Theme,
}

/// A paragraph, a heading, a list or another element at the top level of the text.
struct Block {
    source: String,
    /// None if there is nothing to show, for example a comment on a link.
    shown: Option<Kind>,
    code: Vec<Code>,
    /// Its height in each pane that shows it, as far as it is known.
    heights: Vec<Height>,
}

/// How a block is drawn.
enum Kind {
    /// By the viewer.
    Viewer(Part),
    /// Here, because it is aligned or has images.
    Rich(Vec<Paragraph>),
}

/// Fenced code in a block.
struct Code {
    /// The words after the fence.
    fence: String,
    text: String,
    /// The text in its colors, once it was in view.
    colored: Option<Rc<LayoutJob>>,
}

impl Block {
    fn new(source: String) -> Self {
        let shown = match rich::read(&source) {
            Some(paragraphs) => (!paragraphs.is_empty()).then_some(Kind::Rich(paragraphs)),
            None => documentation::markdown(&source).map(Kind::Viewer),
        };
        Self {
            shown,
            code: fenced_code(&source),
            source,
            heights: Vec::new(),
        }
    }

    /// The colored code of the block.
    fn colored(&mut self, colors: &Colors<'_>, size: f32) -> Rc<[Rc<LayoutJob>]> {
        self.code
            .iter_mut()
            .map(|code| {
                let job = code
                    .colored
                    .get_or_insert_with(|| Rc::new(colors.of(&code.fence, &code.text, size)));
                Rc::clone(job)
            })
            .collect()
    }

    fn images(&self) -> impl Iterator<Item = &Image> {
        let paragraphs = match &self.shown {
            Some(Kind::Rich(paragraphs)) => paragraphs.as_slice(),
            _ => &[],
        };
        paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.items)
            .filter_map(|item| match &item.content {
                Content::Image(image) => Some(image),
                _ => None,
            })
    }

    /// Draws all of it with its code in colors, or in one color if `colored` has none.
    fn draw(
        &self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        colored: &Rc<[Rc<LayoutJob>]>,
        (pictures, files): (&Pictures, Files<'_>),
        (code_use, taken): (CodeUse, &Rc<RefCell<Option<String>>>),
    ) {
        let size = TextStyle::Monospace.resolve(ui.style()).size;
        let draw_code = |fence: &str| {
            let colored = Rc::clone(colored);
            let taken = Rc::clone(taken);
            let title = title(fence).to_owned();
            move |ui: &mut Ui, code: String| {
                let code = code.strip_suffix('\n').unwrap_or(&code);
                let known = colored.iter().find(|job| job.text == code);
                let plain = known.is_none().then(|| plain(code, size));
                let Some(job) = known.map(|job| &**job).or(plain.as_ref()) else {
                    return;
                };
                match code_use {
                    CodeUse::Copy => code_block(ui, code, job),
                    CodeUse::Titled { insert } => {
                        if titled_code(ui, (&title, code), job, insert) {
                            *taken.borrow_mut() = Some(code.to_owned());
                        }
                    }
                }
            }
        };
        let draws: Vec<_> = self
            .code
            .iter()
            .map(|code| draw_code(&code.fence))
            .collect();
        match &self.shown {
            Some(Kind::Viewer(part)) => {
                ui.spacing_mut().item_spacing.y = SPACING;
                let viewer = self.code.iter().zip(&draws).fold(
                    CommonMarkViewer::new(),
                    |viewer, (code, draw)| {
                        viewer.render_codeblock_fn(code.fence.as_str(), Some(draw))
                    },
                );
                part.draw(ui, cache, viewer);
            }
            Some(Kind::Rich(paragraphs)) => {
                super::layout::draw(ui, paragraphs, &|image| {
                    pictures.look(files, &image.address)
                });
            }
            None => {}
        }
    }
}

fn fenced_code(text: &str) -> Vec<Code> {
    let mut found: Vec<Code> = Vec::new();
    let mut inside = false;
    for event in Parser::new_ext(text, documentation::options()) {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(fence))) => {
                inside = true;
                found.push(Code {
                    fence: fence.into_string(),
                    text: String::new(),
                    colored: None,
                });
            }
            Event::End(TagEnd::CodeBlock) => inside = false,
            Event::Text(text) if inside => {
                if let Some(code) = found.last_mut() {
                    code.text.push_str(&text);
                }
            }
            _ => {}
        }
    }
    for code in &mut found {
        if code.text.ends_with('\n') {
            code.text.pop();
        }
    }
    found
}

/// The top-level blocks of `text`, each a Markdown text of its own: the definitions of the
/// links it refers to are added to it.
fn split(text: &str) -> Vec<String> {
    let mut events = Parser::new_ext(text, documentation::options()).into_offset_iter();
    let mut found: Vec<(Range<usize>, BTreeSet<String>)> = Vec::new();
    let mut depth = 0_usize;
    for (event, range) in events.by_ref() {
        if depth == 0 && !matches!(event, Event::End(_)) {
            // The indentation of the first line belongs to the block.
            let start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
            found.push((start..range.end, BTreeSet::new()));
        }
        match event {
            // A footnote and what refers to it can be far apart: the text stays whole.
            Event::FootnoteReference(_) | Event::Start(Tag::FootnoteDefinition(_)) => {
                return vec![text.to_owned()];
            }
            Event::Start(tag) => {
                depth += 1;
                if let Tag::Link { link_type, id, .. } | Tag::Image { link_type, id, .. } = tag
                    && matches!(
                        link_type,
                        LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
                    )
                    && let Some((_, references)) = found.last_mut()
                {
                    references.insert(id.into_string());
                }
            }
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    let definitions = events.reference_definitions();
    found
        .into_iter()
        .map(|(range, references)| {
            let mut block = text[range].to_owned();
            for definition in references.iter().filter_map(|id| definitions.get(id)) {
                block.push_str("\n\n");
                block.push_str(&text[definition.span.clone()]);
            }
            block
        })
        .collect()
}

impl Prepared {
    pub(super) fn is_empty(&self) -> bool {
        self.blocks.iter().all(|block| block.shown.is_none())
    }

    /// Sets what can be done with code. The blocks are as high as before only with the same use.
    pub(super) fn use_code(&mut self, code_use: CodeUse) {
        self.code_use = code_use;
    }

    /// The code whose button to put it into the open file was pressed.
    pub(super) fn take_code(&mut self) -> Option<String> {
        self.taken.borrow_mut().take()
    }

    /// Takes over the text. Blocks before and after an edit are kept with their heights.
    pub(super) fn update(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        text.clone_into(&mut self.text);
        self.pictures.retry();
        let sources = split(text);
        let mut old = std::mem::take(&mut self.blocks);
        let before = old
            .iter()
            .zip(&sources)
            .take_while(|(block, source)| block.source == **source)
            .count();
        let after = old[before..]
            .iter()
            .rev()
            .zip(sources[before..].iter().rev())
            .take_while(|(block, source)| block.source == **source)
            .count();
        let kept = old.split_off(old.len() - after);
        let replaced = old.split_off(before);
        let new = sources.len() - after - before;
        for view in &mut self.views {
            view.follow(&(before..before + replaced.len()), new);
        }
        // A block that was edited is probably about as high as it was.
        let edited = replaced.len() == new;
        let mut heights = replaced.into_iter().map(|block| block.heights);
        old.extend(sources.into_iter().skip(before).take(new).map(|source| {
            let mut block = Block::new(source);
            if edited && let Some(heights) = heights.next() {
                block.heights = heights;
                block.doubt_heights();
            }
            block
        }));
        old.extend(kept);
        self.blocks = old;
    }

    /// Draws the blocks in view, and measures some of those that were not laid out in this pane
    /// yet.
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        pane: PaneId,
        (colors, files): (&Colors<'_>, Files<'_>),
    ) {
        let width = ui.available_width();
        self.follow_changes(ui, (pane, width), files);
        ui.spacing_mut().item_spacing.y = 0.0;
        let clip = ui.clip_rect().y_range();
        let fixed = self.view(pane).fixed;
        let mut shown = Vec::new();
        let mut disturbed = false;
        // The blocks to measure, with the place to do it.
        let mut unknown = Vec::new();
        let mut last_in_view = 0;
        // Where the last block ends, from the top of the first one.
        let mut end = 0.0;
        let mut gap = 0.0;
        for (index, block) in self.blocks.iter_mut().enumerate() {
            if block.shown.is_none() {
                continue;
            }
            ui.add_space(gap);
            end += gap;
            gap = GAP;
            let top = ui.cursor().top();
            let known = block.height_or_guess((pane, width), self.look.text_size);
            if !clip.intersects(egui::Rangef::new(top, top + known.points)) {
                if !known.measured {
                    unknown.push((index, top));
                }
                ui.allocate_space(egui::vec2(width, known.points));
                end += known.points;
                continue;
            }
            let colored = block.colored(colors, self.look.code_size);
            let drawn = ui.push_id(index, |ui| {
                let code = (self.code_use, &self.taken);
                block.draw(ui, cache, &colored, (&self.pictures, files), code);
            });
            let place = drawn.response.rect;
            if clip.intersects(place.y_range()) {
                for image in block.images() {
                    self.pictures.want(ui.ctx(), files, &image.address);
                }
                shown.push(Anchor {
                    block: index,
                    top: end,
                    height: place.height(),
                });
            }
            last_in_view = index;
            end += place.height();
            // What follows a block that came from above is no longer where it was.
            disturbed |= fixed.is_some_and(|fixed| index < fixed.block)
                && (place.height() - known.points).abs() > 0.5;
            block.set_height(Height {
                pane,
                points: place.height(),
                measured: true,
            });
        }
        let view = self.view(pane);
        view.total = end;
        if disturbed {
            view.held = view.fixed;
            ui.ctx().request_discard("a block came into view");
            ui.ctx().request_repaint();
        } else {
            view.shown = shown;
        }
        // What comes next when the person reads on goes first.
        let after = unknown.partition_point(|(index, _)| *index < last_in_view);
        unknown.rotate_left(after);
        self.measure(ui, cache, pane, (&unknown, files));
    }

    /// Takes over what the heights depend on: the look, the width and the pictures.
    fn follow_changes(&mut self, ui: &Ui, (pane, width): (PaneId, f32), files: Files<'_>) {
        let look = Look {
            palette: pal().id,
            text_size: TextStyle::Body.resolve(ui.style()).size,
            code_size: TextStyle::Monospace.resolve(ui.style()).size,
            pixels_per_point: ui.ctx().pixels_per_point(),
        };
        if self.look != look {
            self.look = look;
            for block in &mut self.blocks {
                block.doubt_heights();
                for code in &mut block.code {
                    code.colored = None;
                }
            }
        }
        let view = self.view(pane);
        if (view.width - width).abs() >= 0.5 {
            view.width = width;
            for height in self.blocks.iter_mut().flat_map(|block| &mut block.heights) {
                height.measured &= height.pane != pane;
            }
        }
        if let Some(arrived) = self.pictures.receive(ui.ctx()) {
            for block in &mut self.blocks {
                let has = |image: &Image| {
                    pictures::path(files, &image.address).as_ref() == Some(&arrived)
                };
                if block.images().any(has) {
                    block.doubt_heights();
                }
            }
        }
    }

    /// Lays out blocks at places out of view, where nothing of them is shown. Their heights
    /// count from the next frame.
    fn measure(
        &mut self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        pane: PaneId,
        (unknown, files): (&[(usize, f32)], Files<'_>),
    ) {
        if unknown.is_empty() {
            return;
        }
        ui.ctx().request_repaint();
        // A frame can be drawn twice, but has time for this only once.
        let frame = ui.ctx().cumulative_frame_nr();
        if ui.ctx().will_discard() || self.view(pane).measured_in == Some(frame) {
            return;
        }
        self.view(pane).measured_in = Some(frame);
        let mut length = 0;
        for (index, top) in unknown {
            let block = &mut self.blocks[*index];
            length += block.source.len();
            // One that is longer is laid out all the same, alone.
            if length > MEASURED_PER_FRAME && length > block.source.len() {
                break;
            }
            let place = ui.available_rect_before_wrap().with_min_y(*top);
            let builder = egui::UiBuilder::new().id_salt(*index).max_rect(place);
            let mut hidden = ui.new_child(builder);
            // The colors of code do not change its height.
            let code = (self.code_use, &self.taken);
            block.draw(
                &mut hidden,
                cache,
                &Rc::default(),
                (&self.pictures, files),
                code,
            );
            block.set_height(Height {
                pane,
                points: hidden.min_rect().height(),
                measured: true,
            });
        }
    }

    fn view(&mut self, pane: PaneId) -> &mut View {
        let known = self.views.iter().position(|view| view.pane == pane);
        let index = known.unwrap_or_else(|| {
            // No text is this wide, so every height is taken for a guess.
            self.views.push(View::new(pane, 0.0));
            self.views.len() - 1
        });
        &mut self.views[index]
    }
}

impl Colors<'_> {
    /// The code after this fence in the colors of its language, or in one if it is not known.
    fn of(&self, fence: &str, code: &str, size: f32) -> LayoutJob {
        match grammar(self.syntax, fence) {
            Some((syntax, set)) => crate::ui::colored_text(code, (syntax, set, self.theme), size),
            None => plain(code, size),
        }
    }
}

fn plain(code: &str, size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = TextFormat::simple(FontId::monospace(size), pal().ink);
    job.append(code, 0.0, format);
    job
}

/// What to call the code after this fence: its file, if the fence names one, or its language.
fn title(fence: &str) -> &str {
    let mut words = fence.split([' ', ':', ',']).filter(|word| !word.is_empty());
    let language = words.next().unwrap_or_default();
    let mut all = std::iter::once(language).chain(words);
    all.find(|word| word.contains(['/', '.']) && !word.contains(['{', '}', '=']))
        .unwrap_or(language)
}

/// Code below a bar with its title and what can be done with it; true when it is to be put into
/// the open file.
fn titled_code(ui: &mut Ui, (title, code): (&str, &str), job: &LayoutJob, insert: bool) -> bool {
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    let frame = egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(line)
        .corner_radius(radius::CONTROL);
    let mut pressed = false;
    // The viewer lays its blocks out in a row that wraps.
    let column = egui::Layout::top_down(egui::Align::Min);
    let draw = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let bar = egui::vec2(ui.available_width(), CODE_BAR);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let bar = ui.allocate_ui_with_layout(bar, layout, |ui| {
            ui.add_space(3.0);
            let button = IconButton::new(MenuIcon::InsertText, t!("editor.preview.insert_code"));
            pressed = ui.add(button.row().enabled(insert)).clicked();
            let button = IconButton::new(MenuIcon::Copy, t!("editor.preview.copy_code"));
            if ui.add(button.row()).clicked() {
                ui.copy_text(code.to_owned());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                let name = egui::RichText::new(title).monospace().size(size::CAPTION);
                ui.add(egui::Label::new(name.color(pal().muted)).truncate());
            });
        });
        let rect = bar.response.rect;
        ui.painter().hline(rect.x_range(), rect.bottom(), line);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| code_text(ui, code, job, false));
    };
    ui.with_layout(column, |ui| frame.show(ui, draw));
    pressed
}

/// Text of code that can be selected.
fn code_text(
    ui: &mut Ui,
    code: &str,
    job: &LayoutJob,
    framed: bool,
) -> egui::text_edit::TextEditOutput {
    let mut layouter = |ui: &Ui, _: &dyn TextBuffer, width: f32| {
        let mut job = job.clone();
        job.wrap.max_width = width;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut text = code;
    #[expect(
        clippy::disallowed_methods,
        reason = "code to read and select, not a field"
    )]
    let edit = egui::TextEdit::multiline(&mut text)
        .layouter(&mut layouter)
        .desired_width(ui.available_width())
        .desired_rows(1);
    let edit = if framed {
        edit
    } else {
        edit.frame(egui::Frame::NONE)
    };
    edit.show(ui)
}

/// Code in a frame, with text that can be selected and a button that copies it.
fn code_block(ui: &mut Ui, code: &str, job: &LayoutJob) {
    let frame = ui.painter().add(egui::Shape::Noop);
    let output = code_text(ui, code, job, true);
    let area = output.response.rect;
    ui.painter().set(
        frame,
        egui::epaint::RectShape::new(
            area,
            ui.style().noninteractive().corner_radius,
            ui.visuals().extreme_bg_color,
            ui.visuals().widgets.noninteractive.bg_stroke,
            egui::StrokeKind::Outside,
        ),
    );
    let copy = copy_button(ui, area, output.response.id.with("copy"));
    if copy.clicked() {
        let selected = output
            .cursor_range
            .map(|range| range.as_sorted_char_range())
            .filter(|range| !range.is_empty())
            .map(|range| code.char_range(range).to_owned());
        ui.copy_text(selected.unwrap_or_else(|| code.to_owned()));
    }
}

/// Two sheets in the upper right corner of `area`; painted, as the fonts have no such sign.
fn copy_button(ui: &Ui, area: Rect, id: egui::Id) -> egui::Response {
    let place = Rect::from_min_size(
        egui::pos2(area.right() - COPY_SIZE - 3.0, area.top() + 3.0),
        egui::Vec2::splat(COPY_SIZE),
    );
    let label = t!("editor.preview.copy_code");
    let copy = ui
        .interact(place, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::Default);
    copy.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let color = if copy.hovered() {
        pal().ink
    } else {
        pal().muted
    };
    let stroke = egui::Stroke::new(1.0_f32, color);
    let sheet = Rect::from_center_size(place.center(), egui::vec2(7.0, 9.0));
    for (offset, fill) in [
        (egui::vec2(1.5, -1.5), egui::Color32::TRANSPARENT),
        (egui::vec2(-1.5, 1.5), ui.visuals().extreme_bg_color),
    ] {
        let sheet = sheet.translate(offset);
        ui.painter()
            .rect(sheet, 1.5, fill, stroke, egui::StrokeKind::Middle);
    }
    copy.on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use egui::{Context, Event, OutputCommand, PointerButton, Pos2, Shape, vec2};
    use std::path::{Path, PathBuf};
    use syntect::highlighting::ThemeSet;

    pub(super) struct Harness {
        pub(super) ctx: Context,
        cache: CommonMarkCache,
        pub(super) prepared: Prepared,
        syntax: SyntaxSet,
        themes: ThemeSet,
        pub(super) output: egui::FullOutput,
        /// The folder with the pictures.
        root: PathBuf,
    }

    impl Harness {
        pub(super) fn new(text: &str) -> Self {
            Self::with_pictures(text, Path::new("missing"))
        }

        fn with_pictures(text: &str, root: &Path) -> Self {
            let mut harness = Self::unopened(text, root);
            harness.frame(vec![]);
            harness.frame(vec![]);
            harness
        }

        /// A text that no frame was drawn of yet.
        pub(super) fn unopened(text: &str, root: &Path) -> Self {
            let mut harness = Self {
                ctx: Context::default(),
                cache: CommonMarkCache::default(),
                prepared: Prepared::default(),
                syntax: SyntaxSet::load_defaults_newlines(),
                themes: ThemeSet::load_defaults(),
                output: egui::FullOutput::default(),
                root: root.to_path_buf(),
            };
            harness.prepared.update(text);
            harness
        }

        /// One frame of a pane; the first pane has a window 400 points wide and high.
        pub(super) fn frame(&mut self, events: Vec<Event>) {
            self.pane(PaneId::FIRST, 400.0, events);
        }

        pub(super) fn pane(&mut self, pane: PaneId, width: f32, events: Vec<Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 400.0))),
                events,
                ..Default::default()
            };
            let colors = Colors {
                syntax: &self.syntax,
                theme: &self.themes.themes["base16-ocean.dark"],
            };
            let files = Files {
                root: Some(&self.root),
                from: Path::new("notes.md"),
            };
            let (prepared, cache) = (&mut self.prepared, &mut self.cache);
            self.output = self.ctx.run_ui_quiet(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        let salt = egui::IdSalt::new("preview");
                        prepared.show(ui, (salt, pane), |ui, prepared| {
                            prepared.draw(ui, cache, pane, (&colors, files));
                        });
                    });
            });
        }

        fn scroll(&mut self, points: f32) {
            self.frame(vec![Event::PointerMoved(Pos2::new(50.0, 50.0))]);
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -points),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![wheel]);
            for _ in 0..90 {
                self.frame(vec![]);
            }
        }

        /// The texts drawn in the last frame that are in view, with the number of colors
        /// of each.
        fn texts(&self) -> Vec<(String, usize)> {
            fn collect(shape: &Shape, clip: Rect, found: &mut Vec<(String, usize)>) {
                match shape {
                    Shape::Vec(shapes) => {
                        for shape in shapes {
                            collect(shape, clip, found);
                        }
                    }
                    Shape::Text(text) if clip.intersects(text.visual_bounding_rect()) => {
                        let mut colors: Vec<_> = text
                            .galley
                            .job
                            .sections
                            .iter()
                            .map(|section| section.format.color)
                            .collect();
                        colors.sort_by_key(egui::Color32::to_array);
                        colors.dedup();
                        found.push((text.galley.text().to_owned(), colors.len()));
                    }
                    _ => {}
                }
            }
            let mut found = Vec::new();
            for clipped in &self.output.shapes {
                collect(&clipped.shape, clipped.clip_rect, &mut found);
            }
            found
        }

        /// The places of the texts and pictures that are in view, with an empty text for a
        /// picture.
        pub(super) fn places(&self) -> Vec<(String, Rect)> {
            fn collect(shape: &Shape, found: &mut Vec<(String, Rect)>) {
                match shape {
                    Shape::Vec(shapes) => {
                        for shape in shapes {
                            collect(shape, found);
                        }
                    }
                    Shape::Text(text) => {
                        let place = Rect::from_min_size(text.pos, text.galley.size());
                        found.push((text.galley.text().to_owned(), place));
                    }
                    Shape::Rect(rect) if rect.brush.is_some() => {
                        found.push((String::new(), rect.rect));
                    }
                    Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                        found.push((String::new(), mesh.calc_bounds()));
                    }
                    _ => {}
                }
            }
            let mut found = Vec::new();
            for clipped in &self.output.shapes {
                collect(&clipped.shape, &mut found);
            }
            found
        }

        /// The place of the only picture in view.
        fn picture(&self) -> Option<Rect> {
            let mut pictures = self
                .places()
                .into_iter()
                .filter(|(text, _)| text.is_empty());
            let place = pictures.next().map(|(_, place)| place);
            assert!(pictures.next().is_none(), "{:?}", self.places());
            place
        }

        /// Draws frames until a picture is in view.
        fn wait_for_picture(&mut self) -> Rect {
            for _ in 0..1000 {
                self.frame(vec![]);
                if let Some(place) = self.picture() {
                    return place;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("no picture: {:?}", self.places());
        }

        /// Clicks and returns the addresses that were opened.
        fn click(&mut self, at: Pos2) -> Vec<String> {
            self.frame(vec![Event::PointerMoved(at)]);
            let mut opened = Vec::new();
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
                let commands = &self.output.platform_output.commands;
                opened.extend(commands.iter().filter_map(|command| match command {
                    OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                    _ => None,
                }));
            }
            opened
        }

        pub(super) fn shows(&self, text: &str) -> bool {
            self.texts().iter().any(|(shown, _)| shown.contains(text))
        }

        /// The number of colors that the code with this text is drawn in.
        fn colors_of(&self, code: &str) -> usize {
            self.texts()
                .iter()
                .find(|(shown, _)| shown == code)
                .unwrap_or_else(|| panic!("{code:?} is not among {:?}", self.texts()))
                .1
        }
    }

    fn paragraphs(count: usize) -> String {
        (0..count).map(|n| format!("Paragraph {n}.\n\n")).collect()
    }

    #[test]
    fn a_text_is_split_at_its_top_level() {
        assert_eq!(
            split("# A\ntext\nmore\n\n- a\n\n  b\n- c\n\n    code\n\n---\n"),
            [
                "# A\n",
                "text\nmore\n",
                "- a\n\n  b\n- c\n\n    code\n\n",
                "---\n"
            ]
        );
        // The first line keeps its indentation, without which this is no code.
        assert_eq!(
            split("a\n\n    code\n    more\n")[1],
            "    code\n    more\n"
        );
        assert_eq!(split("[only]: https://example.com\n"), Vec::<String>::new());
    }

    #[test]
    fn a_block_has_the_definitions_it_refers_to() {
        let blocks = split("[One], [two][B]\n\nother\n\n[one]: a.md\n[b]: b.md 'B'\n[c]: c.md\n");
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].contains("[one]: a.md") && blocks[0].contains("[b]: b.md 'B'"));
        assert!(!blocks[0].contains("c.md"));
        assert_eq!(blocks[1], "other\n");
    }

    #[test]
    fn a_text_with_footnotes_stays_whole() {
        let text = "a[^1]\n\nb\n\n[^1]: note\n";
        assert_eq!(split(text), [text]);
    }

    #[test]
    fn an_image_leaves_its_description() {
        let harness = Harness::new("![Build][badge]\n\n![](a.png)\n\n[badge]: https://a.b/c.svg\n");
        assert!(harness.shows("Build"));
        assert!(!harness.shows("a.png") && !harness.shows("c.svg"));
    }

    #[test]
    fn only_blocks_in_view_are_drawn_and_all_can_be_scrolled_to() {
        let mut harness = Harness::new(&paragraphs(300));
        assert!(harness.shows("Paragraph 0."));
        assert!(harness.texts().len() < 40, "{}", harness.texts().len());
        harness.scroll(1e6);
        assert!(harness.shows("Paragraph 299."));
        assert!(!harness.shows("Paragraph 0."));
    }

    #[test]
    fn an_edit_lays_out_only_what_it_changed_and_keeps_the_place() {
        let text = paragraphs(300);
        let mut harness = Harness::new(&text);
        harness.scroll(2000.0);
        let place = harness.texts();
        harness
            .prepared
            .update(&text.replace("Paragraph 250.", "Changed.\n\nAnd added."));
        let unknown = |prepared: &Prepared| {
            let blocks = prepared.blocks.iter();
            blocks
                .filter(|block| block.height(PaneId::FIRST).is_none())
                .count()
        };
        assert_eq!(unknown(&harness.prepared), 2);
        harness.frame(vec![]);
        assert_eq!(unknown(&harness.prepared), 0);
        assert_eq!(harness.texts(), place);
        harness.prepared.update(&format!("{text}The very end.\n"));
        harness.scroll(1e6);
        assert!(harness.shows("The very end."));
    }

    #[test]
    fn repeated_blocks_survive_edits() {
        let mut prepared = Prepared::default();
        for text in ["a\n\na\n\na\n", "a\n\na\n", "a\n\na\n\na\n\na\n", "", "a\n"] {
            prepared.update(text);
            let sources: Vec<_> = prepared.blocks.iter().map(|b| b.source.clone()).collect();
            assert_eq!(sources, split(text), "{text:?}");
        }
    }

    #[test]
    fn each_pane_has_its_own_heights() {
        let mut harness = Harness::new(&"many words in one long paragraph ".repeat(30));
        let mut panes = crate::panes::Panes::default();
        panes.split(crate::panes::Direction::Right);
        let other = panes.focused();
        harness.pane(other, 200.0, vec![]);
        let block = &harness.prepared.blocks[0];
        let (wide, narrow) = (block.height(PaneId::FIRST), block.height(other));
        assert!(narrow > wide && wide.is_some(), "{narrow:?} {wide:?}");
        // Another width of one leaves the other alone.
        harness.pane(other, 300.0, vec![]);
        let block = &harness.prepared.blocks[0];
        assert!(block.height(other) < narrow);
        assert_eq!(block.height(PaneId::FIRST), wide);
    }

    #[test]
    fn code_is_colored_by_the_first_word_of_its_fence() {
        let code = "fn main() { let a = \"b\"; } // c";
        for fence in ["rust", "rust,ignore", "Rust no_run", "rs"] {
            let harness = Harness::new(&format!("```{fence}\n{code}\n```\n"));
            assert!(harness.colors_of(code) > 2, "{fence}");
        }
        for fence in ["", "unknown", "text"] {
            let harness = Harness::new(&format!("```{fence}\n{code}\n```\n"));
            assert_eq!(harness.colors_of(code), 1, "{fence}");
        }
        let harness = Harness::new("- item\n\n  ```php\n  <?php echo 'a'; // b\n  ```\n");
        assert!(harness.colors_of("<?php echo 'a'; // b") > 1);
    }

    #[test]
    fn fenced_markdown_is_colored_but_not_the_code_in_it() {
        let code = "# Head\n\n**bold** `code`";
        let harness = Harness::new(&format!("```markdown\n{code}\n```\n"));
        assert!(harness.colors_of(code) > 2);
        // The line breaks have a color of their own, as in every text of several lines.
        for code in ["text\nmore", "text\n```\nfn a() { \"b\" } // c\n```"] {
            let harness = Harness::new(&format!("~~~md\n{code}\n~~~\n"));
            assert_eq!(harness.colors_of(code), 2, "{code}");
        }
    }

    #[test]
    fn common_names_of_languages_are_known() {
        let syntax = SyntaxSet::load_defaults_newlines();
        for name in [
            "rust",
            "js",
            "javascript",
            "ts",
            "typescript",
            "tsx",
            "python",
            "py",
            "php",
            "go",
            "ruby",
            "java",
            "c",
            "cpp",
            "c++",
            "csharp",
            "cs",
            "html",
            "css",
            "json",
            "yaml",
            "yml",
            "toml",
            "sql",
            "sh",
            "bash",
            "shell",
            "xml",
            "http",
            "diff",
            "markdown",
            "md",
        ] {
            assert!(grammar(&syntax, name).is_some(), "{name}");
        }
    }

    #[test]
    fn code_out_of_view_is_colored_when_it_is_reached() {
        let code = "fn last() {}";
        let mut harness = Harness::new(&format!("{}```rust\n{code}\n```\n", paragraphs(100)));
        assert!(harness.prepared.blocks[100].code[0].colored.is_none());
        harness.scroll(1e6);
        assert!(harness.colors_of(code) > 1);
    }

    #[test]
    fn another_theme_colors_the_code_again() {
        let mut harness = Harness::new("```rust\nfn a() {}\n```\n");
        harness.prepared.blocks[0].code[0].colored = Some(Rc::new(plain("fn a() {}", 10.0)));
        harness.frame(vec![]);
        assert_eq!(harness.colors_of("fn a() {}"), 1);
        harness.prepared.look.palette = "another";
        harness.frame(vec![]);
        assert!(harness.colors_of("fn a() {}") > 1);
    }

    #[test]
    fn colored_code_can_be_copied() {
        let mut harness = Harness::new("```rust\nfn a() {}\nfn b() {}\n```\n");
        let at = Pos2::new(388.0, 10.0);
        harness.frame(vec![Event::PointerMoved(at)]);
        let mut copied = Vec::new();
        for pressed in [true, false] {
            harness.frame(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
            copied.extend(harness.output.platform_output.commands.clone());
        }
        let [OutputCommand::CopyText(text)] = &copied[..] else {
            panic!("{copied:?}");
        };
        assert_eq!(text, "fn a() {}\nfn b() {}");
    }

    fn folder_with(name: &str, size: [u32; 2]) -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().expect("a folder");
        let root = dunce::canonicalize(folder.path()).expect("the root");
        image::RgbaImage::from_pixel(size[0], size[1], image::Rgba([200, 30, 30, 255]))
            .save(root.join(name))
            .expect("a png");
        (folder, root)
    }

    #[test]
    fn html_is_aligned_and_wraps() {
        let link = |n: usize| format!("<a href=\"{n}.md\">Link {n}</a>\n");
        let links: String = (0..4).map(link).collect();
        let mut harness = Harness::new(&format!("<p align=\"center\">\n{links}</p>\n"));
        let lines = |harness: &Harness, width: f32| {
            let mut lines: Vec<Rect> = Vec::new();
            for (_, place) in harness.places() {
                match lines.last_mut() {
                    Some(line) if (line.bottom() - place.bottom()).abs() < 1.0 => *line |= place,
                    _ => lines.push(place),
                }
            }
            for line in &lines {
                assert!((line.center().x - width / 2.0).abs() < 1.0, "{line:?}");
                assert!(line.left() >= 0.0 && line.right() <= width, "{line:?}");
            }
            lines.len()
        };
        assert_eq!(lines(&harness, 400.0), 1);
        harness.pane(PaneId::FIRST, 100.0, vec![]);
        harness.pane(PaneId::FIRST, 100.0, vec![]);
        assert!(lines(&harness, 100.0) > 1);
        let harness = Harness::new("<p align=right>one<br>two three</p>");
        let places = harness.places();
        assert_eq!(places.len(), 2);
        assert!(
            places
                .iter()
                .all(|(_, place)| (place.right() - 400.0).abs() < 1.0)
        );
    }

    #[test]
    fn a_long_word_is_cut() {
        let address = format!("https://example.com/{}", "a".repeat(200));
        let harness = Harness::new(&format!("<p><a href=\"{address}\"></a></p>"));
        let places = harness.places();
        assert!(places.len() > 1 && places.iter().all(|(_, place)| place.right() <= 401.0));
        let shown: String = places.into_iter().map(|(text, _)| text).collect();
        assert_eq!(shown, address);
    }

    #[test]
    fn html_that_is_not_known_is_shown_as_written() {
        for html in [
            "<script>alert(1)</script>",
            "<p>a<!-- hidden --></p>",
            "<div align=\"center\">",
        ] {
            let harness = Harness::new(&format!("{html}\n\n**After**\n"));
            let shown: String = harness.texts().into_iter().map(|(text, _)| text).collect();
            assert!(shown.contains(html), "{shown}");
            assert!(shown.contains("After") && !shown.contains("**"), "{shown}");
        }
    }

    #[test]
    fn a_badge_is_a_link_with_its_description() {
        let mut harness = Harness::new(
            "<p><a href=\"LICENSE\"><img alt=\"MIT License\" src=\"https://a.b/c.svg\"></a></p>",
        );
        let (text, place) = harness.places().remove(0);
        assert_eq!(text, "MIT License");
        assert_eq!(harness.click(place.center()), ["LICENSE"]);
        assert!(!harness.shows("a.b"));
    }

    #[test]
    fn descriptions_side_by_side_are_kept_apart() {
        let harness =
            Harness::new("![One](https://a.b/1.svg) ![Two](https://a.b/2.svg) and more\n");
        let places = harness.places();
        let room = |n: usize| places[n + 1].1.left() - places[n].1.right();
        assert_eq!(places.len(), 3, "{places:?}");
        assert!(room(0) > 10.0 && room(1) < 10.0, "{places:?}");
    }

    #[test]
    fn pictures_are_shown_in_their_proportions() {
        let (_folder, root) = folder_with("a b.png", [200, 100]);
        for (source, size) in [
            ("![Logo](a%20b.png)", [200.0, 100.0]),
            ("<img src=\"a b.png\">", [200.0, 100.0]),
            ("<img src=\"a b.png\" width=\"100\">", [100.0, 50.0]),
            ("<img src=\"a b.png\" height=\"20\">", [40.0, 20.0]),
            ("<img src=\"a b.png\" width=100 height=20>", [40.0, 20.0]),
            ("<img src=\"a b.png\" width=\"4000\">", [400.0, 200.0]),
        ] {
            let mut harness = Harness::with_pictures(&format!("{source}\n"), &root);
            let place = harness.wait_for_picture();
            let expected = vec2(size[0], size[1]);
            assert!(
                (place.size() - expected).length() < 1.0,
                "{source}: {place:?}"
            );
            assert!(!harness.shows("Logo"));
        }
    }

    #[test]
    fn the_samples_of_one_block_are_one_block() {
        for sample in crate::timing::samples() {
            let one = ["one list", "footnote", "one line"]
                .iter()
                .any(|name| sample.name.starts_with(name));
            assert_eq!(split(&sample.text).len() == 1, one, "{}", sample.name);
        }
    }

    #[test]
    fn a_picture_in_a_link_can_be_clicked() {
        let (_folder, root) = folder_with("a.png", [40, 40]);
        let mut harness = Harness::unopened("[![Logo](a.png)](guide.md)\n", &root);
        harness.frame(vec![]);
        assert!(harness.shows("Logo"), "its description, until it was read");
        let place = harness.wait_for_picture();
        assert_eq!(harness.click(place.center()), ["guide.md"]);
    }

    #[test]
    fn a_picture_is_read_when_it_is_reached_and_moves_only_its_block() {
        let (_folder, root) = folder_with("a.png", [50, 300]);
        let text = format!("{}![Logo](a.png)\n", paragraphs(100));
        let mut harness = Harness::with_pictures(&text, &root);
        let read = |harness: &Harness| {
            let files = Files {
                root: Some(&harness.root),
                from: Path::new("notes.md"),
            };
            harness.prepared.pictures.look(files, "a.png") != pictures::Shown::Description
        };
        for _ in 0..20 {
            harness.frame(vec![]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!read(&harness));
        let heights = |harness: &Harness| -> Vec<_> {
            let blocks = harness.prepared.blocks.iter();
            blocks.map(|block| block.height(PaneId::FIRST)).collect()
        };
        let before = heights(&harness);
        harness.scroll(1e6);
        for _ in 0..1000 {
            harness.frame(vec![]);
            if read(&harness) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(read(&harness));
        let after = heights(&harness);
        assert_eq!(before[..100], after[..100]);
        assert_eq!(after[100], Some(300.0));
        harness.scroll(1e6);
        assert!(harness.picture().is_some());
    }
}

/// The stages between a text and its preview, timed one by one. See [`crate::timing`].
#[cfg(test)]
pub(crate) mod timings {
    use super::{Block, Colors, Files, Prepared, split};
    use crate::RunUiQuiet as _;
    use crate::panes::PaneId;
    use crate::timing::{self, Times};
    use egui::{Pos2, RawInput, Rect, vec2};
    use egui_commonmark::CommonMarkCache;
    use std::hint::black_box;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use syntect::{highlighting::ThemeSet, parsing::SyntaxSet};

    pub(crate) const STAGES: [&str; 3] = ["Split", "Prepare", "First view"];

    /// The times of [`STAGES`] for a text that was not shown before, in a column as wide as
    /// the preview makes it at most.
    pub(crate) fn stages(text: &str) -> [Times; 3] {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let colors = Colors {
            syntax: &syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
        };
        let files = Files {
            root: None,
            from: Path::new("sample.md"),
        };
        let input = || RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(860.0, 900.0))),
            ..Default::default()
        };
        let ctx = timing::context();
        let mut cache = CommonMarkCache::default();
        timing::measure(|| {
            let start = Instant::now();
            let sources = split(text);
            let parsed = start.elapsed();
            let start = Instant::now();
            let blocks: Vec<_> = sources.into_iter().map(Block::new).collect();
            let made = start.elapsed();
            let mut prepared = Prepared {
                blocks,
                ..Prepared::default()
            };
            // egui forgets layouts that a frame did not use.
            for _ in 0..2 {
                let _ = ctx.run_ui_quiet(input(), |_| {});
            }
            let mut drawn = Duration::ZERO;
            let output = ctx.run_ui_quiet(input(), |ui| {
                let start = Instant::now();
                let salt = egui::IdSalt::new("preview");
                prepared.show(ui, (salt, PaneId::FIRST), |ui, prepared| {
                    prepared.draw(ui, &mut cache, PaneId::FIRST, (&colors, files));
                });
                // A first table makes egui draw the frame twice.
                drawn += start.elapsed();
            });
            black_box(output);
            [parsed, made, drawn]
        })
    }

    /// Whether every block was laid out in the first pane.
    pub(crate) fn is_measured(prepared: &Prepared) -> bool {
        let mut blocks = prepared.blocks.iter();
        blocks.all(|block| block.shown.is_none() || block.height(PaneId::FIRST).is_some())
    }

    #[test]
    #[ignore = "measures the stages of drawing a preview; run it alone in release mode"]
    fn preview_stage_timings() {
        timing::print_head("Preview stages");
        for sample in timing::documents() {
            for (stage, times) in STAGES.iter().zip(&stages(&sample.text)) {
                timing::print_row(&sample.name, stage, times);
            }
        }
    }
}
