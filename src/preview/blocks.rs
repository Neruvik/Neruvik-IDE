//! The blocks of a rendered Markdown file. Only those in view are laid out, and an edit lays
//! out again only the ones it changed, so a long file costs no more than a short one.

use crate::documentation::{self, Part};
use crate::panes::PaneId;
use crate::{Ui, pal};
use egui::text::LayoutJob;
use egui::{FontId, Rect, TextBuffer, TextFormat, TextStyle};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use syntect::highlighting::Theme;
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// The room between two blocks, as the viewer leaves it between paragraphs.
const GAP: f32 = 17.0;

/// The width and height of the button that copies code.
const COPY_SIZE: f32 = 18.0;

/// The room between the parts of a block.
const SPACING: f32 = 6.0;

/// A text made ready to be drawn, for as long as it stays the same.
#[derive(Default)]
pub(crate) struct Prepared {
    text: String,
    blocks: Vec<Block>,
    look: Look,
    /// The width of each pane that the heights of the blocks were measured for.
    widths: Vec<(PaneId, f32)>,
}

/// What the height of a block and the colors of its code depend on, other than the width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    palette: &'static str,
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
    /// None if there is nothing to show, for example an image without a description.
    part: Option<Part>,
    code: Vec<Code>,
    /// Its height in each pane where it was laid out.
    heights: Vec<(PaneId, f32)>,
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
        Self {
            part: documentation::markdown(&source),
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

    fn height(&self, pane: PaneId) -> Option<f32> {
        self.heights
            .iter()
            .find(|(id, _)| *id == pane)
            .map(|(_, height)| *height)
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
        self.blocks.iter().all(|block| block.part.is_none())
    }

    /// Takes over the text. Blocks before and after an edit are kept with their heights.
    pub(super) fn update(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        text.clone_into(&mut self.text);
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
        old.truncate(before);
        let changed = before..sources.len() - after;
        old.extend(
            sources
                .into_iter()
                .skip(changed.start)
                .take(changed.len())
                .map(Block::new),
        );
        old.extend(kept);
        self.blocks = old;
    }

    /// Draws the blocks in view, and measures those that were not laid out in this pane yet.
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        pane: PaneId,
        colors: &Colors<'_>,
    ) {
        let look = Look {
            palette: pal().id,
            code_size: TextStyle::Monospace.resolve(ui.style()).size,
            pixels_per_point: ui.ctx().pixels_per_point(),
        };
        if self.look != look {
            self.look = look;
            self.widths.clear();
            for code in self.blocks.iter_mut().flat_map(|block| &mut block.code) {
                code.colored = None;
            }
        }
        self.measure_for(pane, ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let view = ui.clip_rect().y_range();
        let mut first = true;
        for (index, block) in self.blocks.iter_mut().enumerate() {
            if block.part.is_none() {
                continue;
            }
            if !std::mem::take(&mut first) {
                ui.add_space(GAP);
            }
            let top = ui.cursor().top();
            let known = block.height(pane);
            if let Some(height) = known
                && !view.intersects(egui::Rangef::new(top, top + height))
            {
                ui.allocate_space(egui::vec2(ui.available_width(), height));
                continue;
            }
            // Out of view only the height counts, which the colors do not change.
            let colored = if top <= view.max {
                block.colored(colors, look.code_size)
            } else {
                Rc::default()
            };
            let draw_code = move |ui: &mut Ui, code: String| {
                let code = code.strip_suffix('\n').unwrap_or(&code);
                match colored.iter().find(|job| job.text == code) {
                    Some(job) => code_block(ui, code, job),
                    None => code_block(ui, code, &plain(code, look.code_size)),
                }
            };
            let drawn = ui.push_id(index, |ui| {
                ui.spacing_mut().item_spacing.y = SPACING;
                let viewer = block
                    .code
                    .iter()
                    .fold(CommonMarkViewer::new(), |viewer, code| {
                        viewer.render_codeblock_fn(code.fence.as_str(), Some(&draw_code))
                    });
                if let Some(part) = &block.part {
                    part.draw(ui, cache, viewer);
                }
            });
            let height = drawn.response.rect.height();
            if known != Some(height) {
                block.heights.retain(|(id, _)| *id != pane);
                block.heights.push((pane, height));
            }
        }
    }

    /// Forgets the heights in this pane if it was as wide as this when they were measured.
    fn measure_for(&mut self, pane: PaneId, width: f32) {
        let same = self
            .widths
            .iter()
            .any(|(id, measured)| *id == pane && (measured - width).abs() < 0.5);
        if same {
            return;
        }
        self.widths.retain(|(id, _)| *id != pane);
        self.widths.push((pane, width));
        for block in &mut self.blocks {
            block.heights.retain(|(id, _)| *id != pane);
        }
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

/// The grammar named by the first word after a fence, as in `rust,ignore`.
fn grammar<'a>(
    defaults: &'a SyntaxSet,
    fence: &str,
) -> Option<(&'a SyntaxReference, &'a SyntaxSet)> {
    let word = fence
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | ':'))
        .find(|word| !word.is_empty())?;
    let extension = match word.to_ascii_lowercase().as_str() {
        "typescript" => "ts".to_owned(),
        "csharp" => "cs".to_owned(),
        "shell" | "console" => "sh".to_owned(),
        other => other.to_owned(),
    };
    let file = format!("code.{extension}");
    let file = Path::new(&file);
    let set = crate::grammars::set_for(defaults, file);
    let plain = set.find_syntax_plain_text();
    let syntax = Some(crate::ui::editor::syntax_for(set, file))
        .filter(|syntax| syntax.name != plain.name)
        .or_else(|| set.find_syntax_by_token(&extension))
        .filter(|syntax| syntax.name != plain.name)?;
    Some((syntax, set))
}

fn plain(code: &str, size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = TextFormat::simple(FontId::monospace(size), pal().ink);
    job.append(code, 0.0, format);
    job
}

/// Code in a frame, with text that can be selected and a button that copies it.
fn code_block(ui: &mut Ui, code: &str, job: &LayoutJob) {
    let frame = ui.painter().add(egui::Shape::Noop);
    let mut layouter = |ui: &Ui, _: &dyn TextBuffer, width: f32| {
        let mut job = job.clone();
        job.wrap.max_width = width;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut text = code;
    let output = egui::TextEdit::multiline(&mut text)
        .layouter(&mut layouter)
        .desired_width(ui.available_width())
        .desired_rows(1)
        .show(ui);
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
            .map(|range| text.char_range(range).to_owned());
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
    use syntect::highlighting::ThemeSet;

    struct Harness {
        ctx: Context,
        cache: CommonMarkCache,
        prepared: Prepared,
        syntax: SyntaxSet,
        themes: ThemeSet,
        output: egui::FullOutput,
    }

    impl Harness {
        fn new(text: &str) -> Self {
            let mut harness = Self {
                ctx: Context::default(),
                cache: CommonMarkCache::default(),
                prepared: Prepared::default(),
                syntax: SyntaxSet::load_defaults_newlines(),
                themes: ThemeSet::load_defaults(),
                output: egui::FullOutput::default(),
            };
            harness.prepared.update(text);
            harness.frame(vec![]);
            harness.frame(vec![]);
            harness
        }

        /// One frame of a pane; the first pane has a window 400 points wide and high.
        fn frame(&mut self, events: Vec<Event>) {
            self.pane(PaneId::FIRST, 400.0, events);
        }

        fn pane(&mut self, pane: PaneId, width: f32, events: Vec<Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 400.0))),
                events,
                ..Default::default()
            };
            let colors = Colors {
                syntax: &self.syntax,
                theme: &self.themes.themes["base16-ocean.dark"],
            };
            let (prepared, cache) = (&mut self.prepared, &mut self.cache);
            self.output = self.ctx.run_ui_quiet(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| prepared.draw(ui, cache, pane, &colors));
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

        fn shows(&self, text: &str) -> bool {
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
            blocks.filter(|block| block.heights.is_empty()).count()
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
}
