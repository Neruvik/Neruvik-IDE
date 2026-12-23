//! The two texts of a comparison, each with its own gutter, and what connects their changes.

use super::folds::{Hidden, View};
use super::scroll::Sync;
use super::{Alignment, Block, Match, Side, align, row_at};
use crate::diff_view::Colors;
use crate::diff_view::Whitespace;
use crate::ui::editor::{Edit, Look, Margin, Ready, TEXT_TOP, carried, fold_lines, view_id};
use crate::{App, Color32, Context, Document, FontId, Path, Stroke, Ui, Workspace, pal};
use egui::{Id, Rect, Role, ScrollArea, Shape, Vec2, WidgetInfo, pos2, vec2};
use neruvik_editor::gutter::{
    self, ActionId, ColorRole, Column, ColumnId, Columns, Decoration, EDGE, Event, Extent, Fill,
    Icon, Mark,
};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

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
pub(crate) struct Sides {
    /// Tells the folds these sides made in the editor from those of another comparison.
    serial: u64,
    texts: [String; 2],
    whitespace: Whitespace,
    /// Spaces and tabs are drawn.
    blanks: bool,
    /// The change the counter is at.
    current: usize,
    jump: Option<usize>,
    /// The documents of the sides that are only read.
    readers: [Option<Document>; 2],
    cache: Option<Cached>,
    /// The texts that changed since `cache` was made.
    stale: [bool; 2],
    /// Long runs of unchanged lines are folded.
    collapse: bool,
    /// The runs are to be found again, rather than followed as they are.
    refold: bool,
    hidden: Vec<Hidden>,
    /// Where runs were that were opened, in characters of the right text: they stay open.
    opened: Vec<usize>,
    /// Grows whenever other lines are to be folded.
    version: u64,
    /// The version each side has folded, and the state its folds were in then.
    folded: [Option<(u64, u64)>; 2],
    /// What the last frame showed, to stay there when the texts change.
    seen: Option<Seen>,
    /// Where to scroll in the next frame.
    scroll_to: Option<f32>,
    /// How far both texts are scrolled to the right, and how far they can be.
    across: f32,
    reach: f32,
}

impl Default for Sides {
    fn default() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(1);
        Self {
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            texts: Default::default(),
            whitespace: Whitespace::default(),
            blanks: false,
            current: 0,
            jump: None,
            readers: [None, None],
            cache: None,
            stale: [false; 2],
            collapse: false,
            refold: true,
            hidden: Vec::new(),
            opened: Vec::new(),
            version: 0,
            folded: [None; 2],
            seen: None,
            scroll_to: None,
            across: 0.0,
            reach: 0.0,
        }
    }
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
        self.refold |= self.change_text(side, text);
    }

    /// Shows what was typed on the right side. What is folded stays folded and nothing else
    /// folds, so that no line disappears while it is worked on.
    pub(crate) fn follow_text(&mut self, text: &str) {
        self.change_text(Side::Right, text);
    }

    fn change_text(&mut self, side: Side, text: &str) -> bool {
        let shown = &mut self.texts[side as usize];
        if shown == text {
            return false;
        }
        if side == Side::Right {
            let places = self.hidden.iter_mut().map(|hidden| &mut hidden.at);
            for at in places.chain(&mut self.opened) {
                *at = carried(*at, shown, text);
            }
        }
        text.clone_into(shown);
        self.stale[side as usize] = true;
        true
    }

    pub(crate) fn collapses(&self) -> bool {
        self.collapse
    }

    /// Folds long runs of unchanged lines, or shows every line.
    pub(crate) fn set_collapse(&mut self, collapse: bool) {
        if self.collapse != collapse {
            self.collapse = collapse;
            self.refold = true;
            self.opened.clear();
        }
    }

    pub(crate) fn whitespace(&self) -> Whitespace {
        self.whitespace
    }

    pub(crate) fn set_whitespace(&mut self, whitespace: Whitespace) {
        self.refold |= self.whitespace != whitespace;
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
    /// Every line of both texts.
    lines: [Vec<Line>; 2],
    /// What is left of them on screen.
    view: View,
    sync: Sync,
}

/// A line of one side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Line {
    /// Its row in the alignment.
    pub(super) row: usize,
    /// Where it starts in the text, in bytes and in characters.
    byte: usize,
    pub(super) char: usize,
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
        let mut cached = Self {
            whitespace,
            view: View::default(),
            sync: Sync::default(),
            lines,
            alignment,
        };
        cached.hide(&[]);
        cached
    }

    /// Leaves these runs of lines out of what is on screen.
    fn hide(&mut self, hidden: &[Hidden]) {
        self.view = View::new(&self.alignment, &self.lines, hidden);
        self.sync = Sync::new(self.view.rows(&self.alignment), ROW);
    }

    /// The line of the right text this far down on screen.
    fn right_line_at(&self, offset: f32) -> usize {
        self.view.real_line(Side::Right, row_at(offset / ROW))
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
    /// Lines the texts up again after they changed, and folds what is to be folded. The right
    /// side, which may be edited, stays where it is on screen. `keep` are places in the right
    /// text that are not to be folded.
    fn ensure_alignment(&mut self, keep: &[usize]) {
        let known = self
            .cache
            .as_ref()
            .filter(|cached| self.stale == [false; 2] && cached.whitespace == self.whitespace);
        if known.is_some() && !self.refold {
            return;
        }
        let same_text = self.stale == [false; 2];
        // The line at the top stays there when lines above it fold or open.
        let top = self.seen.and_then(|seen| {
            let cached = self.cache.as_ref().filter(|_| !self.stale[1])?;
            Some((cached.right_line_at(seen.right), seen.right % ROW))
        });
        let mut cached = match self.cache.take() {
            Some(cached) if same_text && cached.whitespace == self.whitespace => cached,
            _ => Cached::new(&self.texts, self.whitespace),
        };
        self.stale = [false; 2];
        self.hidden = if !self.collapse {
            Vec::new()
        } else if std::mem::take(&mut self.refold) {
            super::folds::unchanged(&cached.alignment, &cached.lines, &self.opened, keep)
        } else {
            super::folds::still_unchanged(&self.hidden, &cached.alignment, &cached.lines)
        };
        self.refold = false;
        cached.hide(&self.hidden);
        self.version += 1;
        let last = cached.alignment.blocks.len().saturating_sub(1);
        self.current = self.current.min(last);
        self.jump = self.jump.map(|jump| jump.min(last));
        if let Some(seen) = self.seen {
            let right = top.map_or(seen.right, |(line, into)| {
                cached.view.display_line(Side::Right, line) as f32 * ROW + into
            });
            let scroll = cached
                .sync
                .scroll_for(Side::Right, right, seen.scroll, seen.view);
            self.scroll_to = Some(scroll);
        }
        self.cache = Some(cached);
    }

    /// Opens a folded run on both sides, for good.
    fn open(&mut self, index: usize) {
        if index < self.hidden.len() {
            self.opened.push(self.hidden.remove(index).at);
            self.refresh_view();
        }
    }

    /// Shows the lines again after `hidden` changed.
    fn refresh_view(&mut self) {
        let top = self
            .seen
            .zip(self.cache.as_ref())
            .map(|(seen, cached)| (seen, cached.right_line_at(seen.right), seen.right % ROW));
        let Some(cached) = &mut self.cache else {
            return;
        };
        cached.hide(&self.hidden);
        self.version += 1;
        if let Some((seen, line, into)) = top {
            let right = cached.view.display_line(Side::Right, line) as f32 * ROW + into;
            let scroll = cached
                .sync
                .scroll_for(Side::Right, right, seen.scroll, seen.view);
            self.scroll_to = Some(scroll);
        }
    }

    /// Takes over the runs the editor opened on its own: for a jump into one, or for an edit
    /// at its edge.
    fn follow_folds(&mut self, tab: &Document) {
        let folds = &tab.view.folds;
        if tab.view.folded_for != Some(self.serial)
            || (!self.stale[1]
                && self.folded[1].is_some_and(|(_, state)| state == folds.generation()))
        {
            return;
        }
        let lines = crate::carets::Lines::new(&tab.text);
        let folded: Vec<Hidden> = folds
            .folded(&tab.text)
            .into_iter()
            .map(|(first, last)| Hidden::new(first, last, lines.start(first)))
            .collect();
        let gone = self.hidden.iter().filter(|old| {
            let line = lines.line(old.at.min(lines.end(lines.count() - 1)));
            !folded.iter().any(|new| new.holds(line))
        });
        let gone: Vec<usize> = gone.map(|old| old.at).collect();
        self.opened.extend(gone);
        if self.hidden != folded {
            self.hidden = folded;
            if self.stale == [false; 2] {
                self.refresh_view();
            }
        }
    }

    /// Folds the runs on a side, unless its document has them folded already.
    fn fold_document(
        &mut self,
        ctx: &Context,
        cached: &Cached,
        (side, id): (Side, Id),
        tab: &mut Document,
    ) {
        let state = |tab: &Document| Some((self.version, tab.view.folds.generation()));
        if tab.view.folded_for == Some(self.serial) && self.folded[side as usize] == state(tab) {
            return;
        }
        let wanted = super::folds::spans(&self.hidden, side, &cached.alignment, &cached.lines);
        if wanted != tab.view.folds.folded(&tab.text) {
            fold_lines(ctx, id, tab, &wanted);
        }
        tab.view.folded_for = Some(self.serial);
        self.folded[side as usize] = state(tab);
    }

    /// The document of a side that is only read, with its runs folded.
    fn reader(&mut self, ctx: &Context, cached: &Cached, side: Side, path: &Path) -> Document {
        let text = &self.texts[side as usize];
        let mut reader = self.readers[side as usize]
            .take()
            .filter(|reader| reader.text == *text && reader.relative == path)
            .unwrap_or_else(|| Document::reading(path, text));
        self.fold_document(ctx, cached, (side, reader_id(side)), &mut reader);
        reader
    }
}

/// The id of the text of a side that is only read.
fn reader_id(side: Side) -> Id {
    Id::unique(("compare-reader", side as usize))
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

/// The background of the line that stands for folded lines, from edge to edge.
fn marker_fill() -> Color32 {
    pal().soft_line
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
        if cached.view.is_marker(side, at) {
            marks.push(solid(Extent::Line(at), marker_fill()));
            continue;
        }
        let (line, start) = cached.view.line(side, at);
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
            let start = start + before.chars().count();
            let end = start + marked.chars().count();
            marks.push(solid(Extent::Text(start..end), word_color));
        }
    }
    for block in cached.view.blocks() {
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

/// Joins the lines of each change in view on the left with those on the right, and the lines
/// that stand for the same folded ones.
fn connect(
    ui: &Ui,
    area: Rect,
    offsets: [f32; 2],
    view: &View,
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
    let band = |left: &Range<usize>, right: &Range<usize>| {
        let (left, right) = (span(left, offsets[0]), span(right, offsets[1]));
        let seen = left.0.min(right.0) <= area.bottom() && left.1.max(right.1) >= area.top();
        seen.then(|| {
            vec![
                pos2(area.left(), left.0),
                pos2(area.right(), right.0),
                pos2(area.right(), right.1),
                pos2(area.left(), left.1),
            ]
        })
    };
    for (left, right) in view.markers() {
        if let Some(points) = band(&(left..left + 1), &(right..right + 1)) {
            painter.add(Shape::convex_polygon(points, marker_fill(), Stroke::NONE));
        }
    }
    for (index, block) in view.blocks().iter().enumerate() {
        let Some(points) = band(&block.left, &block.right) else {
            continue;
        };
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
        self.fold_sides(ui.ctx(), sides, shown);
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
            .and_then(|block| cached.view.blocks().get(block))
            .map(|block| cached.sync.scroll_to_row(block.first_row, view));
        if let Some(offset) = jump.or(wanted) {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let (done, unfold) = scroll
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
        if let Some(index) = unfold {
            sides.open(index);
            ui.ctx().request_repaint();
        }
        done
    }

    /// Lines the texts up and folds the same runs of unchanged lines on both sides.
    fn fold_sides(&mut self, ctx: &Context, sides: &mut Sides, shown: Shown<'_>) {
        let Some((index, _)) = shown.ready else {
            sides.ensure_alignment(&[]);
            return;
        };
        let tab = &mut self.tabs[*index];
        sides.follow_folds(tab);
        let id = view_id(self.workspace.as_ref().map(Workspace::root), tab);
        let mut keep = Vec::new();
        if ctx.memory(|memory| memory.has_focus(id)) {
            keep.push(tab.view.cursor);
            keep.extend(tab.view.carets.list().iter().map(|caret| caret.head));
        }
        sides.ensure_alignment(&keep);
        if let Some(cached) = sides.cache.take() {
            sides.fold_document(ctx, &cached, (Side::Right, id), tab);
            sides.cache = Some(cached);
        }
    }

    /// The two texts in `area`, with the comparison scrolled this far; what was done in them,
    /// and the folded run whose marker was clicked.
    fn sides_at(
        &mut self,
        ui: &mut Ui,
        sides: &mut Sides,
        cached: &Cached,
        (area, scroll): (Rect, f32),
        shown: Shown<'_>,
    ) -> (Done, Option<usize>) {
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
        connect(ui, link, offsets, &cached.view, current);

        let count = cached.view.line_count(Side::Left);
        let marks = button_marks(cached.view.blocks(), shown.buttons, count);
        let mut done = Done::default();
        let mut unfold = None;
        let mut reach: f32 = 0.0;
        for (side, area) in [(Side::Left, left), (Side::Right, right)] {
            let offset = offsets[side as usize];
            let lines = lines_in(offset, view, cached.view.line_count(side));
            let decorations =
                decorations(cached, side, &sides.texts[side as usize], lines, current);
            let part = Part {
                side,
                area,
                offset: vec2(sides.across, offset),
                room: vec2(sides.reach, cached.sync.height()),
                buttons: shown.buttons,
                marks: &marks,
                decorations: &decorations,
                blanks: sides.blanks,
            };
            let ready = shown.ready.filter(|_| side == Side::Right);
            let drawn = if let Some((index, ready)) = ready {
                self.draw_part(ui, &part, |app, ui, look| {
                    app.draw_editor(ui, *index, ready, look)
                })
            } else {
                let mut reader = sides.reader(ui.ctx(), cached, side, shown.path);
                let drawn = self.draw_part(ui, &part, |app, ui, look| {
                    let marks = if side == Side::Left { part.marks } else { &[] };
                    app.draw_reader(ui, reader_id(side), &mut reader, marks, look)
                });
                if side == Side::Right && shown.can_open {
                    done.open_at = open_click(&drawn, &reader);
                }
                sides.readers[side as usize] = Some(reader);
                drawn
            };
            reach = reach.max(drawn.reach);
            unfold = unfold.or(drawn.edit.unfold);
            if side == Side::Left {
                let blocks = &cached.alignment.blocks;
                let count = cached.lines[0].len();
                done.pressed = drawn
                    .edit
                    .gutter
                    .and_then(|event| pressed(event, blocks, shown.buttons, count));
            }
            sides.follow_caret(ui.ctx(), cached, &part, drawn.moved);
            if ready.is_some() {
                done.edit = Some(drawn.edit);
            }
        }
        sides.reach = reach.max(0.0);
        (done, unfold)
    }

    /// One text with its gutter at the middle of the comparison.
    fn draw_part(
        &mut self,
        ui: &mut Ui,
        part: &Part<'_>,
        draw: impl FnOnce(&mut Self, &mut Ui, &Look<'_>) -> Edit,
    ) -> Drawn {
        let (columns, code, beside) = part.layout();
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(part.area));
        ui.set_clip_rect(part.area.intersect(ui.clip_rect()));
        let look = Look {
            font: FontId::monospace(13.0),
            row_height: ROW,
            margin: Margin::Beside(&columns, beside.intersect(ui.clip_rect())),
            current_line: false,
            wrap: false,
            decorations: part.decorations,
            blanks: part.blanks,
        };
        let start = code.min - vec2(0.0, TEXT_TOP);
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(start, code.max)));
        child.set_clip_rect(code.intersect(ui.clip_rect()));
        let output = ScrollArea::both()
            .id_salt(("compare-text", part.side as usize))
            .auto_shrink([false, false])
            .animated(false)
            .scroll_source(egui::scroll_area::ScrollSource::NONE)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .scroll_offset(part.offset)
            .show(&mut child, |ui| {
                // Past its end the text goes on being scrolled along with the other side.
                // The room is the same in every frame, or the scroll area springs back.
                ui.set_min_size(code.size() + part.room + vec2(0.0, TEXT_TOP));
                ui.horizontal_top(|ui| draw(self, ui, &look)).inner
            });
        let edit = output.inner;
        Drawn {
            reach: edit.width + TEXT_LEFT + TEXT_RIGHT - code.width(),
            moved: output.state.clamped_offset(),
            edit,
        }
    }
}

/// One of the two texts, and where it is drawn.
struct Part<'a> {
    side: Side,
    area: Rect,
    /// How far the text is scrolled.
    offset: Vec2,
    /// How far it can be scrolled, at least.
    room: Vec2,
    /// The columns of the buttons, which only the left side has.
    buttons: &'a [Button],
    marks: &'a [Mark],
    decorations: &'a [Decoration],
    blanks: bool,
}

/// What came of drawing one text.
struct Drawn {
    edit: Edit,
    /// Where the text wants to be scrolled to.
    moved: Vec2,
    /// How much wider the text is than its room.
    reach: f32,
}

impl Part<'_> {
    /// The columns of the gutter, and the places of the text and of the gutter.
    fn layout(&self) -> (Columns, Rect, Rect) {
        let numbers = Column::Numbers { width: NUMBERS };
        let (mut code, mut beside) = (self.area, self.area);
        let columns = match self.side {
            Side::Left => {
                let buttons = self.buttons.iter().map(|button| Column::Marks {
                    id: button.column(),
                    width: BUTTONS,
                });
                Columns::new(gutter::Side::Right, buttons.chain([numbers]).collect())
            }
            Side::Right => Columns::new(gutter::Side::Left, vec![numbers]),
        };
        match self.side {
            Side::Left => {
                code.max.x = (code.max.x - columns.width()).max(code.min.x);
                beside.min.x = code.max.x;
            }
            Side::Right => {
                code.min.x = (code.min.x + columns.width()).min(code.max.x);
                beside.max.x = code.min.x;
            }
        }
        (columns, code, beside)
    }
}

/// The character of a text that is only read where a click asks to edit it.
fn open_click(drawn: &Drawn, reader: &Document) -> Option<usize> {
    let response = drawn.edit.response.as_ref()?;
    let label = t!("compare.edit");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    let clicked = response.clicked() && drawn.edit.unfold.is_none();
    clicked.then_some(reader.view.cursor)
}

impl Sides {
    /// Scrolls to where a text went to show its caret, together with the other one.
    fn follow_caret(&mut self, ctx: &Context, cached: &Cached, part: &Part<'_>, moved: Vec2) {
        let offset = part.offset;
        if (moved.x - offset.x).abs() > 0.5 {
            self.across = moved.x;
            self.reach = self.reach.max(moved.x);
            ctx.request_repaint();
        }
        let Some(seen) = self.seen.filter(|_| (moved.y - offset.y).abs() > 0.5) else {
            return;
        };
        let scroll = cached
            .sync
            .scroll_for(part.side, moved.y, seen.scroll, seen.view);
        self.scroll_to = Some(scroll);
        // Texts that changed as well are lined up around the caret.
        self.seen = Some(Seen {
            right: cached.sync.offset(Side::Right, scroll, seen.view),
            ..seen
        });
        ctx.request_repaint();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{RunUiQuiet, compare::Compare, tools, ui::editor::Layout};
    use egui::{Context, Event as Input, Key, Modifiers, Pos2, Rect};
    use std::{fs, io};

    /// Two texts lined up, and all of their lines.
    pub(in crate::compare) fn whole(left: &str, right: &str) -> (Alignment, [Vec<Line>; 2]) {
        let cached = Cached::new(&[left.to_owned(), right.to_owned()], Whitespace::Keep);
        (cached.alignment, cached.lines)
    }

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

    /// A hundred lines with one changed in the middle, its unchanged ones folded.
    fn folded() -> io::Result<Harness> {
        let (before, after) = (lines(0..50, "a"), lines(51..100, "a"));
        let mut harness = Harness::new(
            &format!("{before}old\n{after}"),
            &format!("{before}new\n{after}"),
        )?;
        if let Some(compare) = &mut harness.app.compare {
            compare.sides.set_collapse(true);
        }
        harness.settle();
        Ok(harness)
    }

    /// The text on screen on the left and on the right.
    fn on_screen(harness: &Harness) -> [String; 2] {
        let left = harness.compare().sides.readers[0].as_ref().expect("drawn");
        let right = &harness.app.tabs[0];
        [left, right].map(|tab| {
            let shown = tab.view.folds.display_text();
            shown.unwrap_or(&tab.text).to_owned()
        })
    }

    fn hidden(harness: &Harness) -> usize {
        harness.compare().sides.hidden.len()
    }

    #[test]
    fn unchanged_lines_fold_on_both_sides() -> io::Result<()> {
        let harness = folded()?;
        let around = |middle: &str| {
            // The caret is on the first line. An empty line stands for each run.
            let before = "a 0\na 1\na 2\na 3\n\na 47\na 48\na 49";
            format!("{before}\n{middle}\na 51\na 52\na 53\n\n")
        };
        assert_eq!(on_screen(&harness), [around("old"), around("new")]);
        let cached = harness.compare().sides.cache.as_ref().expect("aligned");
        let block = &cached.view.blocks()[0];
        assert_eq!((block.left.clone(), block.right.clone()), (8..9, 8..9));
        assert_eq!(
            cached.alignment.blocks[0].right,
            50..51,
            "in the whole text"
        );
        Ok(())
    }

    #[test]
    fn a_run_opens_on_both_sides_and_stays_open() -> io::Result<()> {
        let mut harness = folded()?;
        if let Some(compare) = &mut harness.app.compare {
            compare.sides.open(0);
        }
        harness.settle();
        assert_eq!(hidden(&harness), 1);
        for text in on_screen(&harness) {
            assert!(
                text.contains("a 20\n") && !text.contains("a 70\n"),
                "{text}"
            );
        }
        // The left side changes, as it does when a change is staged.
        if let Some(compare) = &mut harness.app.compare {
            let left = format!("first\n{}", compare.sides.text(Side::Left));
            compare.sides.set_text(Side::Left, &left);
        }
        harness.settle();
        assert_eq!(hidden(&harness), 1);
        assert!(on_screen(&harness)[1].contains("a 20\n"));
        Ok(())
    }

    #[test]
    fn a_jump_into_folded_lines_opens_them_on_both_sides() -> io::Result<()> {
        let mut harness = folded()?;
        let start = line_start(&harness, 80);
        harness.app.tabs[0].jump_to(start);
        harness.app.focus_editor = true;
        harness.settle();
        assert_eq!(harness.app.tabs[0].cursor_position().line, 80);
        for text in on_screen(&harness) {
            assert!(
                text.contains("a 80\n") && !text.contains("a 20\n"),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn typing_folds_nothing_else_and_keeps_what_is_folded() -> io::Result<()> {
        let mut harness = folded()?;
        let start = line_start(&harness, 50);
        harness.app.tabs[0].jump_to(start);
        harness.app.focus_editor = true;
        harness.settle();
        harness.frame(vec![Input::Text("X".into())]);
        harness.settle();
        assert!(harness.app.tabs[0].text.contains("\nXnew\na 51\n"));
        assert_eq!(hidden(&harness), 2);
        assert!(on_screen(&harness)[1].contains("a 49\nXnew\na 51\n"));
        // The change goes away, but its line stays where it is worked on.
        let left = harness.compare().sides.text(Side::Left).to_owned();
        harness.app.apply_formatted_text(0, left);
        harness.settle();
        assert_eq!(on_screen(&harness)[0], on_screen(&harness)[1]);
        assert!(on_screen(&harness)[1].contains("a 49\nold\na 51\n"));
        Ok(())
    }

    #[test]
    fn a_text_that_is_only_read_copies_its_folded_lines_and_takes_no_input() -> io::Result<()> {
        let mut harness = folded()?;
        harness
            .ctx
            .memory_mut(|memory| memory.request_focus(reader_id(Side::Left)));
        harness.settle();
        let select_all = Input::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
            time: Some(harness.time + 0.05),
            events: vec![select_all, Input::Copy],
            ..egui::RawInput::default()
        };
        let app = &mut harness.app;
        let output = harness.ctx.run_ui_quiet(input, |ui| app.workbench(ui));
        let left = harness.compare().sides.text(Side::Left).to_owned();
        let copied: Vec<_> = output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, [left.as_str()]);
        harness.frame(vec![Input::Text("X".into()), Input::Paste("Y".into())]);
        harness.key(Key::Backspace);
        let reader = harness.compare().sides.readers[0].as_ref().expect("drawn");
        assert_eq!(reader.text, left);
        assert!(!harness.app.tabs[0].dirty());
        Ok(())
    }

    #[test]
    fn typing_on_the_line_of_a_run_opens_it_and_edits_there() -> io::Result<()> {
        let mut harness = folded()?;
        harness.app.focus_editor = true;
        harness.settle();
        for _ in 0..4 {
            harness.key(Key::ArrowDown);
        }
        assert_eq!(hidden(&harness), 2, "the caret alone opens nothing");
        harness.frame(vec![Input::Text("X".into())]);
        harness.settle();
        assert!(harness.app.tabs[0].text.contains("a 3\nXa 4\na 5\n"));
        assert_eq!(hidden(&harness), 1);
        Ok(())
    }
}
