//! The two texts of a comparison, each with its own gutter, and what connects their changes.

use super::scroll::Sync;
use super::{Alignment, Block, Compare, Match, Side, align, row_at};
use crate::diff_view::Colors;
use crate::diff_view::Whitespace;
use crate::ui::editor::{Edit, Highlight, Look, Margin, Ready, Source, TEXT_TOP};
use crate::{App, Color32, FontId, Stroke, Ui, pal};
use egui::{Id, Rect, ScrollArea, Shape, pos2, vec2};
use neruvik_editor::gutter::{
    self, ActionId, CaretLine, ColorRole, Column, ColumnId, Columns, Decoration, EDGE, Event,
    Extent, Fill, Gutter, Icon, LineRows, Mark, TextArea,
};
use std::ops::Range;

const ROW: f32 = 20.0;
/// The room between the sides, where a change of one meets that of the other.
const LINK: f32 = 28.0;
/// Points between a side's text and what is left of it.
const TEXT_LEFT: f32 = 6.0;
const NUMBERS: f32 = 42.0;
const ARROWS: f32 = 32.0;

/// The arrows that move a change to the other side.
const TAKES: ColumnId = ColumnId("compare.take");
/// Moves the change that starts at the line to the working copy.
const TAKE: ActionId = ActionId("compare.take");

/// What is worked out from the two texts.
pub(super) struct Cached {
    whitespace: Whitespace,
    pub(super) alignment: Alignment,
    sync: Sync,
    lines: [Vec<Line>; 2],
}

/// A line of one side.
struct Line {
    /// Its row in the alignment.
    row: usize,
    /// Where it starts in the text, in bytes and in characters.
    byte: usize,
    char: usize,
}

impl Cached {
    fn new(texts: &[String; 2], whitespace: Whitespace) -> Self {
        let alignment = align(&texts[0], &texts[1], whitespace);
        let lines = [Side::Left, Side::Right].map(|side| {
            let (mut byte, mut char) = (0, 0);
            let rows = alignment
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.line(side).is_some());
            texts[side as usize]
                .split('\n')
                .zip(rows)
                .map(|(text, (row, _))| {
                    let line = Line { row, byte, char };
                    byte += text.len() + 1;
                    char += text.chars().count() + 1;
                    line
                })
                .collect()
        });
        Self {
            whitespace,
            sync: Sync::new(&alignment.rows, ROW),
            lines,
            alignment,
        }
    }

    /// Where a line of a side starts, in characters.
    pub(super) fn line_start(&self, side: Side, line: usize) -> Option<usize> {
        self.lines[side as usize].get(line).map(|line| line.char)
    }
}

/// What the comparison showed in the last frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    scroll: f32,
    view: f32,
    /// How far the right side was scrolled.
    right: f32,
}

impl Compare {
    /// Lines the texts up again after they changed. The right side, which may be edited, stays
    /// where it is on screen.
    fn ensure_alignment(&mut self) {
        if self
            .cache
            .as_ref()
            .is_some_and(|cached| cached.whitespace == self.whitespace)
        {
            return;
        }
        let cached = Cached::new(&self.texts, self.whitespace);
        self.current = self
            .current
            .min(cached.alignment.blocks.len().saturating_sub(1));
        if let Some(seen) = self.seen {
            self.scroll_to = Some(cached.sync.scroll_for(
                Side::Right,
                seen.right,
                seen.scroll,
                seen.view,
            ));
        }
        self.cache = Some(cached);
    }
}

/// The lines of a side in a part of its text this far down and this high.
fn lines_in(offset: f32, view: f32, count: usize) -> Range<usize> {
    let first = row_at(offset / ROW).min(count);
    first..row_at(((offset + view) / ROW).ceil()).clamp(first, count)
}

/// The background of a line, by how it compares with the other side.
fn line_fill(kind: Match, colors: &Colors) -> Option<Color32> {
    match kind {
        Match::Same => None,
        Match::Changed => Some(colors.changed),
        Match::Removed => Some(colors.removed),
        Match::Added => Some(colors.added),
    }
}

/// The color of a change as a whole: what connects its lines on the two sides.
fn block_fill(block: &Block, colors: &Colors) -> Color32 {
    if block.left.is_empty() {
        colors.added
    } else if block.right.is_empty() {
        colors.removed
    } else {
        colors.changed
    }
}

fn current_tint() -> Color32 {
    let accent = pal().accent;
    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 22)
}

/// The backgrounds of a side's lines in view: how they changed, the change the counter is at,
/// the changed words, and the edges where lines of the other side are missing.
fn decorations(
    cached: &Cached,
    side: Side,
    text: &str,
    lines: Range<usize>,
    (current, colors): (usize, &Colors),
) -> Vec<Decoration> {
    let word_color = match side {
        Side::Left => colors.word_removed,
        Side::Right => colors.word_added,
    };
    let solid = |extent, color| Decoration {
        extent,
        fill: Fill::Solid(color),
    };
    let mut marks = Vec::new();
    for at in lines.clone() {
        let line = &cached.lines[side as usize][at];
        let row = &cached.alignment.rows[line.row];
        if let Some(color) = line_fill(row.kind, colors) {
            marks.push(solid(Extent::Line(at), color));
        }
        if row.block == Some(current) {
            marks.push(solid(Extent::Line(at), current_tint()));
        }
        for word in row.words(side) {
            let (from, to) = (line.byte + word.start, line.byte + word.end);
            let (Some(before), Some(marked)) = (text.get(line.byte..from), text.get(from..to))
            else {
                continue;
            };
            let start = line.char + before.chars().count();
            let end = start + marked.chars().count();
            marks.push(solid(Extent::Text(start..end), word_color));
        }
    }
    for block in &cached.alignment.blocks {
        let missing = block.lines(side);
        if missing.is_empty() && (lines.start..=lines.end).contains(&missing.start) {
            marks.push(solid(
                Extent::Above(missing.start),
                block_fill(block, colors),
            ));
        }
    }
    marks
}

/// The arrows beside the changes of the left side that can be moved to the right one.
fn take_marks(alignment: &Alignment) -> Vec<Mark> {
    alignment
        .blocks
        .iter()
        .filter(|block| !block.left.is_empty())
        .map(|block| Mark {
            line: block.left.start,
            icon: Icon::Label("\u{bb}"),
            role: ColorRole::Accent,
            place: gutter::Place::Column(TAKES),
            tooltip: Some(t!("compare.take").into_owned()),
            action: Some(TAKE),
        })
        .collect()
}

/// The lines of a text that is only read.
struct Plain;

impl gutter::Lines for Plain {}

/// A side that is only read, with its colored text.
#[derive(Default)]
pub(super) struct Pane {
    highlight: Highlight,
}

/// Where and with what a side that is only read is drawn.
struct Reading<'a> {
    side: Side,
    area: Rect,
    offset: f32,
    marks: &'a [Mark],
    decorations: &'a [Decoration],
}

impl Pane {
    /// Draws the text with its gutter, which stands at the middle of the comparison; what was
    /// clicked in the gutter.
    fn show(
        &mut self,
        ui: &mut Ui,
        reading: &Reading<'_>,
        text: &str,
        source: &Source<'_>,
    ) -> Option<Event> {
        let area = reading.area;
        let numbers = Column::Numbers { width: NUMBERS };
        let columns = match reading.side {
            Side::Left => Columns::new(
                gutter::Side::Right,
                vec![
                    Column::Marks {
                        id: TAKES,
                        width: ARROWS,
                    },
                    numbers,
                ],
            ),
            Side::Right => Columns::new(gutter::Side::Left, vec![numbers]),
        };
        let mut beside = area;
        let mut code = area;
        match reading.side {
            Side::Left => {
                code.max.x -= columns.width();
                beside.min.x = code.max.x;
            }
            Side::Right => {
                code.min.x += columns.width();
                beside.max.x = code.min.x;
            }
        }
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        let galley = self.highlight.galley(&ui, text, source);
        let origin = pos2(code.left() + TEXT_LEFT, area.top() - reading.offset);
        let rows = LineRows::new(&galley, ROW);
        let mut style = crate::gutter::style(source.font.clone(), ROW);
        style.colors.separator = Color32::TRANSPARENT;
        let lines = TextArea {
            galley: &galley,
            origin,
            rows: &rows,
            band: area.x_range(),
        };
        for decoration in reading.decorations {
            ui.painter().add(decoration.shape(&style, &lines));
        }
        ui.painter()
            .with_clip_rect(code.intersect(ui.clip_rect()))
            .galley(origin, galley, pal().ink);
        Gutter {
            id: Id::unique(("compare-gutter", reading.side as usize)),
            columns: &columns,
            style: &style,
            marks: reading.marks,
            lines: &Plain,
            caret: CaretLine::None,
            rows: &rows,
            text_top: origin.y,
        }
        .show(&mut ui, beside)
    }
}

/// Joins the lines of each change in view on the left with those on the right.
fn connect(
    ui: &Ui,
    area: Rect,
    offsets: [f32; 2],
    blocks: &[Block],
    (current, colors): (usize, &Colors),
) {
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    // An edge without lines is as thick as it is drawn beside the text.
    let span = |lines: &Range<usize>, offset: f32| {
        let y = |line: usize| area.top() + line as f32 * ROW - offset;
        if lines.is_empty() {
            (y(lines.start) - EDGE / 2.0, y(lines.start) + EDGE / 2.0)
        } else {
            (y(lines.start), y(lines.end))
        }
    };
    for (index, block) in blocks.iter().enumerate() {
        let (left, right) = (
            span(&block.left, offsets[0]),
            span(&block.right, offsets[1]),
        );
        if left.0.min(right.0) > area.bottom() || left.1.max(right.1) < area.top() {
            continue;
        }
        let points = vec![
            pos2(area.left(), left.0),
            pos2(area.right(), right.0),
            pos2(area.right(), right.1),
            pos2(area.left(), left.1),
        ];
        let fill = block_fill(block, colors);
        painter.add(Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
        if index == current {
            painter.add(Shape::convex_polygon(points, current_tint(), Stroke::NONE));
        }
    }
}

/// What was done in the two texts during a frame.
#[derive(Default)]
pub(super) struct Done {
    /// The change whose arrow was pressed.
    pub(super) take: Option<usize>,
    /// What was done in the editor of the right side, when there is one.
    pub(super) edit: Option<Edit>,
}

impl App {
    /// The two texts in the rest of `ui`, scrolling together.
    pub(super) fn compared_sides(
        &mut self,
        ui: &mut Ui,
        compare: &mut Compare,
        ready: Option<&(usize, Ready)>,
    ) -> Done {
        compare.ensure_alignment();
        let Some(cached) = compare.cache.take() else {
            return Done::default();
        };
        let view = ui.available_height();
        let mut scroll = ScrollArea::vertical()
            .id_salt("compare-scroll")
            .auto_shrink([false, false]);
        let wanted = compare.scroll_to.take();
        let jump = compare
            .jump
            .take()
            .and_then(|block| cached.alignment.blocks.get(block))
            .map(|block| cached.sync.scroll_to_row(block.first_row, view));
        if let Some(offset) = jump.or(wanted) {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let done = scroll
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(cached.sync.height().max(ROW));
                let area = Rect::from_min_size(
                    ui.max_rect().min + vec2(0.0, viewport.top()),
                    vec2(ui.available_width(), viewport.height()),
                );
                self.sides_at(ui, compare, &cached, (area, viewport.top()), ready)
            })
            .inner;
        compare.cache = Some(cached);
        done
    }

    /// The two texts in `area`, with the comparison scrolled this far.
    fn sides_at(
        &mut self,
        ui: &mut Ui,
        compare: &mut Compare,
        cached: &Cached,
        (area, scroll): (Rect, f32),
        ready: Option<&(usize, Ready)>,
    ) -> Done {
        let view = area.height();
        let half = ((area.width() - LINK) / 2.0).max(0.0);
        let left = Rect::from_min_size(area.min, vec2(half, view));
        let link = Rect::from_min_size(left.right_top(), vec2(LINK, view));
        let right = Rect::from_min_max(link.right_top(), area.max);
        let offsets = [Side::Left, Side::Right].map(|side| cached.sync.offset(side, scroll, view));
        compare.seen = Some(Seen {
            scroll,
            view,
            right: offsets[1],
        });
        let colors = Colors::compare();
        let shown = (compare.current, &colors);
        let marks = [Side::Left, Side::Right].map(|side| {
            let index = side as usize;
            let lines = lines_in(offsets[index], view, cached.lines[index].len());
            decorations(cached, side, &compare.texts[index], lines, shown)
        });
        let blocks = &cached.alignment.blocks;
        connect(ui, link, offsets, blocks, shown);
        let arrows = if compare.editable() {
            take_marks(&cached.alignment)
        } else {
            Vec::new()
        };

        let font = FontId::monospace(13.0);
        let source = self.code_source(&compare.path, &font, ROW);
        let [left_pane, right_pane] = &mut compare.panes;
        let reading = Reading {
            side: Side::Left,
            area: left,
            offset: offsets[0],
            marks: &arrows,
            decorations: &marks[0],
        };
        let take = match left_pane.show(ui, &reading, &compare.texts[0], &source) {
            Some(Event::Action { line, action: TAKE }) => blocks
                .iter()
                .position(|block| !block.left.is_empty() && block.left.start == line),
            _ => None,
        };
        let Some((index, ready)) = ready else {
            let reading = Reading {
                side: Side::Right,
                area: right,
                offset: offsets[1],
                marks: &[],
                decorations: &marks[1],
            };
            right_pane.show(ui, &reading, &compare.texts[1], &source);
            return Done { take, edit: None };
        };
        let look = Look {
            font,
            row_height: ROW,
            margin: Margin::Lines,
            current_line: false,
            wrap: false,
            decorations: &marks[1],
        };
        let (edit, moved) = self.edited_side(ui, right, offsets[1], (*index, ready), &look);
        if (moved - offsets[1]).abs() > 0.5 {
            // The editor brought its caret into view: the comparison goes there with it.
            compare.scroll_to = Some(cached.sync.scroll_for(Side::Right, moved, scroll, view));
            if let Some(seen) = &mut compare.seen {
                // Texts that changed as well are lined up around the caret.
                seen.right = moved;
            }
            ui.ctx().request_repaint();
        }
        Done {
            take,
            edit: Some(edit),
        }
    }

    /// The working copy in its editor, scrolled this far; what was done in it, and where the
    /// editor wants to be scrolled to.
    fn edited_side(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        offset: f32,
        (index, ready): (usize, &Ready),
        look: &Look<'_>,
    ) -> (Edit, f32) {
        let start = area.min - vec2(0.0, TEXT_TOP);
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(start, area.max)));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let output = ScrollArea::vertical()
            .id_salt("compare-editor")
            .auto_shrink([false, false])
            .animated(false)
            .scroll_source(egui::scroll_area::ScrollSource::NONE)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .vertical_scroll_offset(offset)
            .show(&mut child, |ui| {
                // Past its end the text goes on being scrolled along with the other side.
                ui.set_min_height(offset + area.height() + TEXT_TOP);
                ui.horizontal_top(|ui| self.draw_editor(ui, index, ready, look))
                    .inner
            });
        (output.inner, output.state.clamped_offset().y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Path, RunUiQuiet, compare::Compare, tools, ui::editor::Layout};
    use egui::{Context, Event as Input, Key, Modifiers, Pos2, Rect};
    use std::{fs, io};

    /// The app comparing a file with another text, driven frame by frame.
    struct Harness {
        ctx: Context,
        app: App,
        time: f64,
        _project: tempfile::TempDir,
    }

    impl Harness {
        fn new(left: &str, right: &str) -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            let path = Path::new("notes.txt");
            fs::write(project.path().join(path), right)?;
            let ctx = Context::default();
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.open_project(project.path(), &ctx);
            app.open_tab(path);
            let mut compare = Compare::new(path.to_path_buf(), "abc".into());
            compare.texts = [left.to_owned(), right.to_owned()];
            app.compare = Some(compare);
            app.show_tool(tools::Tool::Compare);
            let mut harness = Self {
                ctx,
                app,
                time: 0.0,
                _project: project,
            };
            harness.settle();
            Ok(harness)
        }

        fn frame(&mut self, events: Vec<Input>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            };
            let app = &mut self.app;
            self.ctx.run_ui_quiet(input, |ui| {
                app.shortcuts(&ui.ctx().clone());
                app.workbench(ui);
            });
        }

        fn settle(&mut self) {
            for _ in 0..4 {
                self.frame(vec![]);
            }
        }

        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![Input::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.settle();
        }

        fn compare(&self) -> &Compare {
            self.app.compare.as_ref().expect("the comparison is open")
        }

        fn seen(&self) -> Seen {
            self.compare().seen.expect("a frame was drawn")
        }

        /// How far below the top of the sides a line of the right one is, by the editor that
        /// drew it.
        fn right_line(&self, line: usize) -> f32 {
            let text = &self.compare().texts[1];
            let start: usize = text
                .split('\n')
                .take(line)
                .map(|line| line.chars().count() + 1)
                .sum();
            let layout = Layout::load(&self.ctx).expect("the editor was drawn");
            layout.position(start).y - layout.position(0).y - self.seen().right
        }

        fn scroll_to(&mut self, scroll: f32) {
            if let Some(compare) = &mut self.app.compare {
                compare.scroll_to = Some(scroll);
            }
            self.settle();
        }
    }

    fn lines(range: Range<usize>, name: &str) -> String {
        range.fold(String::new(), |text, line| format!("{text}{name} {line}\n"))
    }

    /// A hundred lines, the left side with sixty more in the middle.
    fn long_deletion() -> io::Result<Harness> {
        let (before, after) = (lines(0..50, "a"), lines(50..100, "a"));
        let gone = lines(0..60, "gone");
        Harness::new(
            &format!("{before}{gone}{after}"),
            &format!("{before}{after}"),
        )
    }

    #[test]
    fn the_counter_brings_a_change_to_the_same_height_on_both_sides() -> io::Result<()> {
        let mut harness = long_deletion()?;
        if let Some(compare) = &mut harness.app.compare {
            compare.jump = Some(0);
        }
        harness.settle();
        let seen = harness.seen();
        let cached = harness.compare().cache.as_ref().expect("aligned");
        let left = 50.0 * ROW - cached.sync.offset(Side::Left, seen.scroll, seen.view);
        assert!((left - harness.right_line(50)).abs() < 1.0);
        assert!((left - seen.view / 3.0).abs() < 1.0, "{left}");
        Ok(())
    }

    #[test]
    fn a_caret_that_leaves_the_view_takes_the_comparison_along() -> io::Result<()> {
        let mut harness = long_deletion()?;
        harness.scroll_to(0.0);
        harness.app.focus_editor = true;
        harness.settle();
        for _ in 0..75 {
            harness.key(Key::ArrowDown);
        }
        let caret = harness.app.tabs[0].cursor_position().line;
        assert_eq!(caret, 75);
        let (at, view) = (harness.right_line(caret), harness.seen().view);
        assert!((0.0..=view - ROW).contains(&at), "{at} of {view}");
        for _ in 0..75 {
            harness.key(Key::ArrowUp);
        }
        let at = harness.right_line(0);
        assert!((-1.0..=view - ROW).contains(&at), "{at} of {view}");
        Ok(())
    }

    #[test]
    fn typing_out_of_view_shows_the_caret_and_edits_there() -> io::Result<()> {
        let mut harness = long_deletion()?;
        let start = line_start(&harness, 80);
        harness.app.tabs[0].jump_to(start);
        harness.app.focus_editor = true;
        harness.settle();
        harness.scroll_to(0.0);
        assert!(harness.right_line(80) > harness.seen().view, "out of view");
        harness.frame(vec![Input::Text("X".into())]);
        harness.settle();
        assert!(harness.app.tabs[0].text.contains("\nXa 80\n"));
        let at = harness.right_line(80);
        assert!((0.0..=harness.seen().view - ROW).contains(&at), "{at}");
        Ok(())
    }

    /// The character a line of the open file starts at.
    fn line_start(harness: &Harness, line: usize) -> usize {
        let text = &harness.app.tabs[0].text;
        text.split('\n')
            .take(line)
            .map(|line| line.chars().count() + 1)
            .sum()
    }

    #[test]
    fn deleting_a_line_leaves_the_edited_side_where_it_is() -> io::Result<()> {
        let mut harness = long_deletion()?;
        harness.scroll_to(700.0);
        let before = harness.seen().right;
        // A line in view above the anchor, where the sides are lined up.
        let line = row_at(before / ROW) + 3;
        let text = harness.app.tabs[0].text.clone();
        let mut kept: Vec<&str> = text.split('\n').collect();
        kept.remove(line);
        harness.app.apply_formatted_text(0, kept.join("\n"));
        harness.app.tabs[0].formatted_cursor = None;
        harness.settle();
        assert!((harness.seen().right - before).abs() < 1.0);
        Ok(())
    }

    #[test]
    fn lines_know_where_they_start_in_bytes_and_characters() {
        let texts = ["\u{17c}\u{f3}\n\nb".to_owned(), "b".to_owned()];
        let cached = Cached::new(&texts, Whitespace::Keep);
        let starts: Vec<_> = cached.lines[0]
            .iter()
            .map(|line| (line.byte, line.char))
            .collect();
        assert_eq!(starts, [(0, 0), (5, 3), (6, 4)]);
        assert_eq!(cached.line_start(Side::Right, 1), None);
    }

    #[test]
    fn missing_lines_leave_an_edge_and_no_room() {
        let texts = ["a\nb\nc".to_owned(), "a\nc".to_owned()];
        let cached = Cached::new(&texts, Whitespace::Keep);
        let colors = Colors::compare();
        let marks = |side: Side, count| {
            decorations(&cached, side, &texts[side as usize], 0..count, (9, &colors))
        };
        assert_eq!(
            marks(Side::Left, 3),
            [Decoration {
                extent: Extent::Line(1),
                fill: Fill::Solid(colors.removed)
            }]
        );
        assert_eq!(
            marks(Side::Right, 2),
            [Decoration {
                extent: Extent::Above(1),
                fill: Fill::Solid(colors.removed)
            }]
        );
        assert_eq!(take_marks(&cached.alignment)[0].line, 1);
    }
}
