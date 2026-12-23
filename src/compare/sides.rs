//! The two texts of a comparison, each with its own gutter, and what connects their changes.

use super::scroll::Sync;
use super::{Alignment, Block, Match, Side, align, row_at};
use crate::diff_view::Colors;
use crate::diff_view::Whitespace;
use crate::ui::editor::{
    Edit, Highlight, Layout, Look, Margin, Ready, Source, TEXT_TOP, draw_blanks, paint_blanks,
};
use crate::{App, Color32, FontId, Path, Stroke, Ui, pal};
use egui::{CursorIcon, Id, Rect, Role, ScrollArea, Sense, Shape, Vec2, WidgetInfo, pos2, vec2};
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
const BUTTONS: f32 = 32.0;
/// Room after the longest line when the texts are scrolled to their right end.
const TEXT_RIGHT: f32 = 40.0;

/// Moves the left side's lines of a change to the right side.
pub(crate) const TAKE: ActionId = ActionId("compare.take");

/// A button beside every change, in a column of its own between the two texts.
#[derive(Clone, Debug)]
pub(crate) struct Button {
    pub(crate) action: ActionId,
    pub(crate) glyph: &'static str,
    pub(crate) role: ColorRole,
    pub(crate) tooltip: String,
    /// Also beside changes that only add lines, which the left side has nothing of.
    pub(crate) additions: bool,
    /// Its column keeps its room while the button cannot be used.
    pub(crate) enabled: bool,
}

impl Button {
    fn column(&self) -> ColumnId {
        ColumnId(self.action.0)
    }

    fn is_beside(&self, block: &Block) -> bool {
        self.enabled && (self.additions || !block.left.is_empty())
    }
}

/// Two texts next to each other that scroll together, with their changes joined.
#[derive(Default)]
pub(crate) struct Sides {
    texts: [String; 2],
    whitespace: Whitespace,
    /// Spaces and tabs are drawn.
    blanks: bool,
    /// The change the counter is at.
    current: usize,
    jump: Option<usize>,
    /// What the sides that are only read keep between frames.
    panes: [Pane; 2],
    cache: Option<Cached>,
    /// What the last frame showed, to stay there when the texts change.
    seen: Option<Seen>,
    /// Where to scroll in the next frame.
    scroll_to: Option<f32>,
    /// How far both texts are scrolled to the right, and how far they can be.
    across: f32,
    reach: f32,
}

impl Sides {
    /// The texts, shown from their first change, or from the last one.
    pub(crate) fn new(texts: [String; 2], last: bool) -> Self {
        let first = if last { usize::MAX } else { 0 };
        Self {
            texts,
            current: first,
            jump: Some(first),
            scroll_to: Some(0.0),
            ..Self::default()
        }
    }

    pub(crate) fn text(&self, side: Side) -> &str {
        &self.texts[side as usize]
    }

    /// Shows `text` on a side; the view stays where it is.
    pub(crate) fn set_text(&mut self, side: Side, text: &str) {
        let shown = &mut self.texts[side as usize];
        if shown != text {
            text.clone_into(shown);
            self.cache = None;
        }
    }

    pub(crate) fn whitespace(&self) -> Whitespace {
        self.whitespace
    }

    pub(crate) fn set_whitespace(&mut self, whitespace: Whitespace) {
        self.whitespace = whitespace;
    }

    pub(crate) fn show_blanks(&mut self, blanks: bool) {
        self.blanks = blanks;
    }

    pub(crate) fn change_count(&self) -> usize {
        self.cache
            .as_ref()
            .map_or(0, |cached| cached.alignment.blocks.len())
    }

    pub(crate) fn current_change(&self) -> usize {
        self.current
    }

    /// Goes to a change `by` places away, if there is any.
    pub(crate) fn step(&mut self, by: isize) {
        if let Some(last) = self.change_count().checked_sub(1) {
            self.current = self.current.saturating_add_signed(by).min(last);
            self.jump = Some(self.current);
        }
    }

    pub(crate) fn jump_to_first(&mut self) {
        self.jump = Some(0);
    }

    /// A change and the character of the right text it starts at.
    pub(crate) fn change(&self, index: usize) -> Option<(&Block, usize)> {
        let cached = self.cache.as_ref()?;
        let block = cached.alignment.blocks.get(index)?;
        let start = cached
            .line_start(Side::Right, block.right.start)
            .unwrap_or_else(|| self.texts[1].chars().count());
        Some((block, start))
    }
}

/// What is worked out from the two texts.
struct Cached {
    whitespace: Whitespace,
    alignment: Alignment,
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
    fn line_start(&self, side: Side, line: usize) -> Option<usize> {
        self.lines[side as usize].get(line).map(|line| line.char)
    }
}

/// What the comparison showed in the last frame.
#[derive(Clone, Copy, Debug)]
struct Seen {
    scroll: f32,
    view: f32,
    /// How far the right side was scrolled.
    right: f32,
}

impl Sides {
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
        let last = cached.alignment.blocks.len().saturating_sub(1);
        self.current = self.current.min(last);
        self.jump = self.jump.map(|jump| jump.min(last));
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

/// The line of the left side that the buttons of a change are beside: its first one, or the one
/// after the place where the left side lacks lines.
fn button_line(block: &Block, count: usize) -> usize {
    block.left.start.min(count.saturating_sub(1))
}

/// The buttons beside the changes; `count` is how many lines the left side has.
fn button_marks(blocks: &[Block], buttons: &[Button], count: usize) -> Vec<Mark> {
    let marks = buttons.iter().flat_map(|button| {
        blocks
            .iter()
            .filter(|block| button.is_beside(block))
            .map(|block| Mark {
                line: button_line(block, count),
                icon: Icon::Label(button.glyph),
                role: button.role,
                place: gutter::Place::Column(button.column()),
                tooltip: Some(button.tooltip.clone()),
                action: Some(button.action),
            })
    });
    marks.collect()
}

/// The change whose button was clicked, with what the button does.
fn pressed(
    event: Event,
    blocks: &[Block],
    buttons: &[Button],
    count: usize,
) -> Option<(ActionId, usize)> {
    let Event::Action { line, action } = event else {
        return None;
    };
    let button = buttons.iter().find(|button| button.action == action)?;
    let block = blocks
        .iter()
        .position(|block| button.is_beside(block) && button_line(block, count) == line)?;
    Some((action, block))
}

/// The lines of a text that is only read.
struct Plain;

impl gutter::Lines for Plain {}

/// A side that is only read, with its colored text.
#[derive(Default)]
struct Pane {
    highlight: Highlight,
}

/// Where and with what a side that is only read is drawn.
struct Reading<'a> {
    side: Side,
    area: Rect,
    offset: f32,
    /// How far the text is scrolled to the right.
    across: f32,
    /// The columns of the buttons, which only the left side has.
    buttons: &'a [Button],
    marks: &'a [Mark],
    decorations: &'a [Decoration],
    blanks: bool,
    /// What a click in the text does, when it does something.
    click: Option<&'a str>,
}

/// What came of a side that is only read.
#[derive(Default)]
struct Read {
    event: Option<Event>,
    /// The character of the text that was clicked.
    clicked: Option<usize>,
    /// How much wider the text is than its room.
    reach: f32,
}

impl Pane {
    /// Draws the text with its gutter, which stands at the middle of the comparison.
    fn show(
        &mut self,
        ui: &mut Ui,
        reading: &Reading<'_>,
        text: &str,
        source: &Source<'_>,
    ) -> Read {
        let area = reading.area;
        let numbers = Column::Numbers { width: NUMBERS };
        let columns = match reading.side {
            Side::Left => Columns::new(
                gutter::Side::Right,
                reading
                    .buttons
                    .iter()
                    .map(|button| Column::Marks {
                        id: button.column(),
                        width: BUTTONS,
                    })
                    .chain([numbers])
                    .collect(),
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
        let origin = pos2(
            code.left() + TEXT_LEFT - reading.across,
            area.top() - reading.offset,
        );
        let rows = LineRows::new(&galley, ROW);
        let mut style = crate::gutter::style(source.font.clone(), ROW);
        style.colors.separator = Color32::TRANSPARENT;
        let lines = TextArea {
            galley: &galley,
            origin,
            rows: &rows,
            band: area.x_range(),
        };
        let inside = ui.painter().with_clip_rect(code.intersect(ui.clip_rect()));
        for decoration in reading.decorations {
            // Words scrolled to the side stay out of the gutter, which whole lines cross.
            let painter = match decoration.extent {
                Extent::Text(_) => &inside,
                Extent::Line(_) | Extent::Above(_) => ui.painter(),
            };
            painter.add(decoration.shape(&style, &lines));
        }
        inside.galley(origin, std::sync::Arc::clone(&galley), pal().ink);
        if reading.blanks {
            paint_blanks(&inside, &galley, origin);
        }
        let clicked = reading.click.and_then(|label| {
            let name = Id::unique(("compare-text", reading.side as usize));
            let response = ui
                .interact(code, name, Sense::click())
                .on_hover_cursor(CursorIcon::Text);
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
            let at = response.interact_pointer_pos().unwrap_or(code.min);
            response
                .clicked()
                .then(|| galley.cursor_from_pos(at - origin).index.0)
        });
        let event = Gutter {
            id: Id::unique(("compare-gutter", reading.side as usize)),
            columns: &columns,
            style: &style,
            marks: reading.marks,
            lines: &Plain,
            caret: CaretLine::None,
            rows: &rows,
            text_top: origin.y,
        }
        .show(&mut ui, beside);
        Read {
            event,
            clicked,
            reach: galley.size().x + TEXT_LEFT + TEXT_RIGHT - code.width(),
        }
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
pub(crate) struct Done {
    /// The button that was clicked and the change it is beside.
    pub(crate) pressed: Option<(ActionId, usize)>,
    /// What was done in the editor of the right side, when there is one.
    pub(crate) edit: Option<Edit>,
    /// The character that was clicked in a right side that can be opened for editing.
    pub(crate) open_at: Option<usize>,
}

/// What two texts are shown with.
#[derive(Clone, Copy)]
pub(crate) struct Shown<'a> {
    /// The file they are versions of.
    pub(crate) path: &'a Path,
    pub(crate) buttons: &'a [Button],
    /// The editor of the right side, when it is edited.
    pub(crate) ready: Option<&'a (usize, Ready)>,
    /// The right side is only read, but a click in it asks to edit it there.
    pub(crate) can_open: bool,
}

impl App {
    /// The two texts in the rest of `ui`, scrolling together.
    pub(crate) fn show_sides(&mut self, ui: &mut Ui, sides: &mut Sides, shown: Shown<'_>) -> Done {
        sides.ensure_alignment();
        let Some(cached) = sides.cache.take() else {
            return Done::default();
        };
        let view = ui.available_height();
        if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            sides.across -= ui.input(|input| input.smooth_scroll_delta.x);
        }
        sides.across = sides.across.clamp(0.0, sides.reach);
        let mut scroll = ScrollArea::vertical()
            .id_salt("compare-scroll")
            .auto_shrink([false, false]);
        let wanted = sides.scroll_to.take();
        let jump = sides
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
                self.sides_at(ui, sides, &cached, (area, viewport.top()), shown)
            })
            .inner;
        sides.cache = Some(cached);
        done
    }

    /// The two texts in `area`, with the comparison scrolled this far.
    fn sides_at(
        &mut self,
        ui: &mut Ui,
        sides: &mut Sides,
        cached: &Cached,
        (area, scroll): (Rect, f32),
        shown: Shown<'_>,
    ) -> Done {
        let view = area.height();
        let half = ((area.width() - LINK) / 2.0).max(0.0);
        let left = Rect::from_min_size(area.min, vec2(half, view));
        let link = Rect::from_min_size(left.right_top(), vec2(LINK, view));
        let right = Rect::from_min_max(link.right_top(), area.max);
        let offsets = [Side::Left, Side::Right].map(|side| cached.sync.offset(side, scroll, view));
        sides.seen = Some(Seen {
            scroll,
            view,
            right: offsets[1],
        });
        let colors = Colors::compare();
        let current = (sides.current, &colors);
        let decorations = [Side::Left, Side::Right].map(|side| {
            let index = side as usize;
            let lines = lines_in(offsets[index], view, cached.lines[index].len());
            decorations(cached, side, &sides.texts[index], lines, current)
        });
        let blocks = &cached.alignment.blocks;
        connect(ui, link, offsets, blocks, current);

        let font = FontId::monospace(13.0);
        let source = self.code_source(shown.path, &font, ROW);
        let count = cached.lines[0].len();
        let marks = button_marks(blocks, shown.buttons, count);
        let reading = Reading {
            side: Side::Left,
            area: left,
            offset: offsets[0],
            across: sides.across,
            buttons: shown.buttons,
            marks: &marks,
            decorations: &decorations[0],
            blanks: sides.blanks,
            click: None,
        };
        let [left_pane, right_pane] = &mut sides.panes;
        let read = left_pane.show(ui, &reading, &sides.texts[0], &source);
        let mut done = Done {
            pressed: read
                .event
                .and_then(|event| pressed(event, blocks, shown.buttons, count)),
            ..Done::default()
        };
        let Some((index, ready)) = shown.ready else {
            let label = shown.can_open.then(|| t!("compare.edit"));
            let reading = Reading {
                side: Side::Right,
                area: right,
                offset: offsets[1],
                buttons: &[],
                marks: &[],
                decorations: &decorations[1],
                click: label.as_deref(),
                ..reading
            };
            let other = right_pane.show(ui, &reading, &sides.texts[1], &source);
            done.open_at = other.clicked;
            sides.reach = read.reach.max(other.reach).max(0.0);
            return done;
        };
        let look = Look {
            font,
            row_height: ROW,
            margin: Margin::Lines,
            current_line: false,
            wrap: false,
            decorations: &decorations[1],
        };
        let offset = vec2(sides.across, offsets[1]);
        let room = right.width() + sides.reach;
        let (edit, moved, reach) =
            self.edited_side(ui, right, (offset, room), (*index, ready), &look);
        if sides.blanks {
            draw_blanks(ui);
        }
        sides.reach = read.reach.max(reach).max(0.0);
        if (moved.x - offset.x).abs() > 0.5 {
            sides.across = moved.x;
            sides.reach = sides.reach.max(moved.x);
            ui.ctx().request_repaint();
        }
        if (moved.y - offset.y).abs() > 0.5 {
            // The editor brought its caret into view: the comparison goes there with it.
            sides.scroll_to = Some(cached.sync.scroll_for(Side::Right, moved.y, scroll, view));
            if let Some(seen) = &mut sides.seen {
                // Texts that changed as well are lined up around the caret.
                seen.right = moved.y;
            }
            ui.ctx().request_repaint();
        }
        done.edit = Some(edit);
        done
    }

    /// The working copy in its editor, scrolled this far in a room this wide; what was done in it, where the editor
    /// wants to be scrolled to, and how much wider it is than its room.
    fn edited_side(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        (offset, room): (Vec2, f32),
        (index, ready): (usize, &Ready),
        look: &Look<'_>,
    ) -> (Edit, Vec2, f32) {
        let start = area.min - vec2(0.0, TEXT_TOP);
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(start, area.max)));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let output = ScrollArea::both()
            .id_salt("compare-editor")
            .auto_shrink([false, false])
            .animated(false)
            .scroll_source(egui::scroll_area::ScrollSource::NONE)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .scroll_offset(offset)
            .show(&mut child, |ui| {
                // Past its end the text goes on being scrolled along with the other side.
                ui.set_min_height(offset.y + area.height() + TEXT_TOP);
                // The same width in every frame, or the scroll area springs back.
                ui.set_min_width(room);
                ui.horizontal_top(|ui| self.draw_editor(ui, index, ready, look))
                    .inner
            });
        let text_right = Layout::load(ui.ctx()).map_or(area.right(), |layout| layout.right());
        let reach = text_right + offset.x + TEXT_RIGHT - area.right();
        (output.inner, output.state.clamped_offset(), reach)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RunUiQuiet, compare::Compare, tools};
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
            compare.sides.texts = [left.to_owned(), right.to_owned()];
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
            self.compare().sides.seen.expect("a frame was drawn")
        }

        /// How far below the top of the sides a line of the right one is, by the editor that
        /// drew it.
        fn right_line(&self, line: usize) -> f32 {
            let text = &self.compare().sides.texts[1];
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
                compare.sides.scroll_to = Some(scroll);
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
            compare.sides.jump_to_first();
        }
        harness.settle();
        let seen = harness.seen();
        let cached = harness.compare().sides.cache.as_ref().expect("aligned");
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
    fn long_lines_scroll_to_the_right_on_both_sides() -> io::Result<()> {
        let long = "word ".repeat(80);
        let mut harness = Harness::new(&format!("{long}{long}\n"), &format!("{long}\n"))?;
        let wheel = |x| Input::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(x, 0.0),
            source: egui::MouseWheelSource::Unknown,
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        };
        let line_left = |harness: &Harness| {
            let layout = Layout::load(&harness.ctx).expect("the editor was drawn");
            layout.position(0).x
        };
        let start = line_left(&harness);
        harness.frame(vec![Input::PointerMoved(egui::pos2(300.0, 400.0))]);
        harness.frame(vec![wheel(-300.0)]);
        harness.settle();
        let across = harness.compare().sides.across;
        assert!(across > 100.0, "{across}");
        assert!((start - line_left(&harness) - across).abs() < 1.0);
        harness.frame(vec![wheel(-9000.0)]);
        harness.settle();
        let sides = &harness.compare().sides;
        assert!((sides.across - sides.reach).abs() < 1.0, "stops at the end");
        let reach = sides.reach;
        harness.settle();
        let sides = &harness.compare().sides;
        assert!((sides.across - reach).abs() < 1.0, "and stays there");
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
    }

    #[test]
    fn buttons_are_beside_changes_and_know_which_one_they_are_for() {
        let texts = ["a\nb\nc".to_owned(), "a\nc\nd".to_owned()];
        let blocks = Cached::new(&texts, Whitespace::Keep).alignment.blocks;
        let button = |additions, enabled| Button {
            action: TAKE,
            glyph: "\u{bb}",
            role: ColorRole::Accent,
            tooltip: String::new(),
            additions,
            enabled,
        };
        let lines = |button: Button| -> Vec<usize> {
            let marks = button_marks(&blocks, &[button], 3);
            marks.iter().map(|mark| mark.line).collect()
        };
        assert_eq!(lines(button(false, true)), [1]);
        // The line added at the end is offered beside the last one of the left side.
        assert_eq!(lines(button(true, true)), [1, 2]);
        assert_eq!(lines(button(true, false)), [0; 0]);
        let click = Event::Action {
            line: 2,
            action: TAKE,
        };
        let hit = |button| pressed(click, &blocks, &[button], 3);
        assert_eq!(hit(button(true, true)), Some((TAKE, 1)));
        assert_eq!(hit(button(false, true)), None);
    }
}
