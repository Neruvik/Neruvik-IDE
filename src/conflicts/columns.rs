//! The texts of the 3-way merge: Local and Incoming to read, Result to edit between them, and
//! the base when it is asked for. Each is the editor that files have, with the buttons of the
//! changes in its gutter, and all of them scroll together.

use super::Click;
use super::editor::look_color;
use crate::carets::Caret;
use crate::compare::part::{BUTTONS, Drawn, LINK, NUMBERS, Part, ROW, lines_in, link};
use crate::compare::scroll::Sync;
use crate::merge::{Column, Kind, Merge, Side, State};
use crate::ui::editor::{carried, refresh_folds, set_editor_selection};
use crate::undo::Snapshot;
use crate::{App, Document, Path, Stroke, Ui};
use egui::{Id, Rect, Role, ScrollArea, Shape, Vec2, WidgetInfo, pos2, vec2};
use neruvik_editor::gutter::{
    self, ActionId, ColorRole, ColumnId, Columns, Decoration, Event, Extent, Fill, Icon, Mark,
    Place,
};
use std::ops::Range;

/// Takes a side's lines of a change into the result.
const APPLY: ActionId = ActionId("conflicts.apply");
/// Takes them back out.
const TAKE_BACK: ActionId = ActionId("conflicts.take-back");
/// The gutter's column with the buttons.
const ARROWS: ColumnId = ColumnId("conflicts.arrows");
/// How much of its color is left of what joins a change that is settled.
const SETTLED: f32 = 0.35;

/// The merge editor of one file.
pub struct Editor {
    pub(super) merge: Merge,
    pub(super) show_base: bool,
    /// Which conflict the counter is at.
    pub(super) current: usize,
    /// A chunk to scroll to.
    jump: Option<usize>,
    /// The chunk the caret was in, to tell whose a line typed between two chunks is.
    caret_chunk: Option<usize>,
    /// What the columns show. The result is always the text of `merge`.
    texts: [Document; 4],
    caret: CaretMove,
    /// The rows changed: the result stays where it is on screen.
    hold: bool,
    seen: Option<Seen>,
    /// Where to scroll in the next frame.
    scroll_to: Option<f32>,
    /// How far the texts are scrolled to the right, and how far they can be.
    across: f32,
    reach: f32,
}

/// Whether the caret of the result was moved from outside its text edit, which then follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CaretMove {
    #[default]
    None,
    Placed,
    /// The result takes the keyboard too.
    Focused,
}

/// What the last frame showed.
#[derive(Clone, Copy, Debug)]
struct Seen {
    scroll: f32,
    view: f32,
    /// How far the result was scrolled.
    result: f32,
}

impl Editor {
    pub(super) fn new(merge: Merge, path: &Path) -> Self {
        let texts = Column::ALL.map(|column| Document::reading(path, &merge.column_text(column)));
        let mut editor = Self {
            merge,
            show_base: false,
            current: 0,
            jump: None,
            caret_chunk: None,
            texts,
            caret: CaretMove::Placed,
            hold: false,
            seen: None,
            scroll_to: Some(0.0),
            across: 0.0,
            reach: 0.0,
        };
        editor.jump = editor.target();
        editor
    }

    /// The conflict the counter is at, or the first change when there are none.
    fn target(&self) -> Option<usize> {
        let conflict = self.merge.conflicts().nth(self.current);
        conflict.map(|(chunk, _)| chunk).or_else(|| {
            let mut chunks = self.merge.chunks().iter();
            chunks.position(|chunk| chunk.kind != Kind::Equal)
        })
    }

    /// Step to the next or previous conflict, which `by` is `1` or `-1` places away.
    pub(super) fn step(&mut self, by: isize) {
        let count = self.merge.conflict_count();
        if count == 0 {
            return;
        }
        self.current = self.current.saturating_add_signed(by).min(count - 1);
        self.jump = self.target();
    }

    /// The first conflict that is still open.
    pub(super) fn first_open(&mut self) {
        if let Some(at) = self.merge.conflicts().position(|(_, open)| open) {
            self.current = at;
        }
        self.jump = self.target();
    }

    pub(super) fn toggle_base(&mut self) {
        self.show_base = !self.show_base;
        self.hold = true;
    }

    /// Changes the merge from outside the result's editor. What it does to the result is one
    /// step to undo there.
    pub(super) fn change<T>(&mut self, change: impl FnOnce(&mut Merge) -> T) {
        self.merge.remember();
        change(&mut self.merge);
        self.merge.remember();
        self.hold = true;
        let text = self.merge.text();
        let result = &mut self.texts[Column::Result as usize];
        if text == result.text {
            return;
        }
        let same = result.text.chars().zip(text.chars());
        let start = same.take_while(|(old, new)| old == new).count();
        // Undoing it puts the caret where the text comes back.
        let before = Snapshot::new(&result.text, &[Caret::at(start)]);
        result.undo.checkpoint(&before);
        result.view.cursor = carried(result.view.cursor, &result.text, &text);
        result.text = text;
        result.changes += 1;
        self.caret = CaretMove::Focused;
        self.follow_caret_chunk();
    }

    fn follow_caret_chunk(&mut self) {
        let line = self.texts[Column::Result as usize].cursor_position().line;
        self.caret_chunk = self.merge.chunk_of_line(line);
    }

    /// Takes over what was typed in the result.
    fn follow_result(&mut self) {
        let result = &self.texts[Column::Result as usize];
        self.merge.edit(&result.text, self.caret_chunk);
        self.hold = true;
    }

    /// Where to scroll to before the texts are drawn in a view this high.
    fn wanted_scroll(&mut self, sync: &Sync<4>, view: f32) -> Option<f32> {
        let held = std::mem::take(&mut self.hold)
            .then_some(self.seen)
            .flatten()
            .map(|seen| {
                sync.scroll_for(Column::Result as usize, seen.result, seen.scroll, seen.view)
            });
        let wanted = self.scroll_to.take();
        let jump = self
            .jump
            .take()
            .map(|chunk| sync.scroll_to_row(self.merge.first_row(chunk, self.show_base), view));
        jump.or(held).or(wanted)
    }

    /// Scrolls to where a text went to show its caret, together with the others.
    fn follow_scroll(
        &mut self,
        ctx: &egui::Context,
        sync: &Sync<4>,
        column: Column,
        (offset, moved): (Vec2, Vec2),
    ) {
        if (moved.x - offset.x).abs() > 0.5 {
            self.across = moved.x;
            self.reach = self.reach.max(moved.x);
            ctx.request_repaint();
        }
        let Some(seen) = self.seen.filter(|_| (moved.y - offset.y).abs() > 0.5) else {
            return;
        };
        let scroll = sync.scroll_for(column as usize, moved.y, seen.scroll, seen.view);
        self.scroll_to = Some(scroll);
        // Rows that change as well are held around the caret.
        self.seen = Some(Seen {
            scroll,
            result: sync.offset(Column::Result as usize, scroll, seen.view),
            ..seen
        });
        ctx.request_repaint();
    }
}

/// The id of a column's editor.
fn text_id(column: Column) -> Id {
    Id::unique(("conflict-text", column as usize))
}

fn side(column: Column) -> Option<Side> {
    match column {
        Column::Local => Some(Side::Local),
        Column::Incoming => Some(Side::Incoming),
        Column::Base | Column::Result => None,
    }
}

/// The columns on screen with their places, all of the same width.
pub(super) fn areas(area: Rect, show_base: bool) -> Vec<(Column, Rect)> {
    let shown = Column::ALL
        .into_iter()
        .filter(|column| show_base || *column != Column::Base);
    let count = if show_base { 4.0 } else { 3.0 };
    let width = ((area.width() - LINK * (count - 1.0)) / count).max(0.0);
    let mut left = area.left();
    shown
        .map(|column| {
            let place = Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
            left += width + LINK;
            (column, place)
        })
        .collect()
}

/// The gutter of a column. The buttons of a side are next to the result.
fn gutter_columns(column: Column) -> Columns {
    let numbers = gutter::Column::Numbers { width: NUMBERS };
    let arrows = gutter::Column::Marks {
        id: ARROWS,
        width: BUTTONS,
    };
    match column {
        Column::Local => Columns::new(gutter::Side::Right, vec![arrows, numbers]),
        Column::Incoming => Columns::new(gutter::Side::Left, vec![arrows, numbers]),
        Column::Base | Column::Result => Columns::new(gutter::Side::Left, vec![numbers]),
    }
}

/// The backgrounds of the changes among these lines of a column, and the edges where it lacks
/// the lines of a change.
fn decorations(merge: &Merge, column: Column, lines: &Range<usize>) -> Vec<Decoration> {
    let mut marks = Vec::new();
    for chunk in 0..merge.chunks().len() {
        let range = merge.range(chunk, column);
        if range.end < lines.start || range.start > lines.end {
            continue;
        }
        let look = match side(column) {
            Some(side) => merge.look(chunk, side),
            None if column == Column::Result => merge.result_look(chunk),
            None => None,
        };
        let Some(look) = look else {
            continue;
        };
        let fill = Fill::Solid(look_color(look));
        if range.is_empty() {
            let extent = Extent::Above(range.start);
            marks.push(Decoration { extent, fill });
        }
        let seen = range.start.max(lines.start)..range.end.min(lines.end);
        marks.extend(seen.map(|line| Decoration {
            extent: Extent::Line(line),
            fill,
        }));
    }
    marks
}

/// The buttons beside the changes of a side, each with its chunk.
fn buttons(merge: &Merge, side: Side) -> Vec<(Mark, usize)> {
    let changed = (0..merge.chunks().len()).filter(|at| merge.chunks()[*at].kind != Kind::Equal);
    let mut buttons = Vec::new();
    for (index, chunk) in changed.enumerate() {
        let apply = merge.can_apply(chunk, side);
        if !merge.changes(chunk, side) || !apply && !merge.is_applied(chunk, side) {
            continue;
        }
        let n = index + 1;
        let (icon, tooltip) = match (apply, side) {
            (true, Side::Local) => (Icon::Label("\u{bb}"), t!("conflicts.arrow.left", n = n)),
            (true, Side::Incoming) => (Icon::Label("\u{ab}"), t!("conflicts.arrow.right", n = n)),
            (false, Side::Local) => (
                Icon::Label("\u{d7}"),
                t!("conflicts.arrow.undo_left", n = n),
            ),
            (false, Side::Incoming) => (
                Icon::Label("\u{d7}"),
                t!("conflicts.arrow.undo_right", n = n),
            ),
        };
        let column = match side {
            Side::Local => Column::Local,
            Side::Incoming => Column::Incoming,
        };
        let mark = Mark {
            line: merge.range(chunk, column).start,
            icon,
            role: match (apply, merge.is_conflict(chunk)) {
                (false, _) => ColorRole::Muted,
                (true, true) => ColorRole::Error,
                (true, false) => ColorRole::Accent,
            },
            place: Place::Column(ARROWS),
            tooltip: Some(tooltip.into_owned()),
            action: Some(if apply { APPLY } else { TAKE_BACK }),
        };
        buttons.push((mark, chunk));
    }
    buttons
}

/// What a click in the gutter of a side asks for.
fn pressed(event: Event, buttons: &[(Mark, usize)], side: Side) -> Option<Click> {
    let Event::Action { line, action } = event else {
        return None;
    };
    let (_, chunk) = buttons
        .iter()
        .find(|(mark, _)| mark.line == line && mark.action == Some(action))?;
    Some(if action == APPLY {
        Click::Apply(*chunk, side)
    } else {
        Click::Revert(*chunk, side)
    })
}

/// Names a text for screen readers, as it is named above.
fn name_text(drawn: &Drawn, column: Column) {
    let Some(response) = &drawn.edit.response else {
        return;
    };
    let name = match column {
        Column::Base => t!("conflicts.base"),
        Column::Local => t!("conflicts.local"),
        Column::Result => t!("conflicts.result"),
        Column::Incoming => t!("conflicts.incoming"),
    };
    response.widget_info(|| WidgetInfo::labeled(Role::MultilineTextInput, true, name.to_string()));
}

/// Joins the lines of each change of a side with those of the result.
fn connect(ui: &Ui, area: Rect, merge: &Merge, side: Side, offsets: &[f32; 4]) {
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let (left, right) = match side {
        Side::Local => (Column::Local, Column::Result),
        Side::Incoming => (Column::Result, Column::Incoming),
    };
    for chunk in 0..merge.chunks().len() {
        let Some(look) = merge.look(chunk, side) else {
            continue;
        };
        let end = |column: Column| (merge.range(chunk, column), offsets[column as usize]);
        let ((left, left_offset), (right, right_offset)) = (end(left), end(right));
        let Some(points) = link(area, (&left, left_offset), (&right, right_offset)) else {
            continue;
        };
        let fill = if merge.state(chunk) == State::Open {
            look_color(look)
        } else {
            look_color(look).gamma_multiply(SETTLED)
        };
        painter.add(Shape::convex_polygon(points, fill, Stroke::NONE));
    }
}

impl App {
    /// The texts in the next `height` points of `ui`, scrolling together.
    pub(super) fn merge_columns(
        &mut self,
        ui: &mut Ui,
        editor: &mut Editor,
        height: f32,
        clicks: &mut Vec<Click>,
    ) {
        let size = vec2(ui.available_width(), height);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        if ui.rect_contains_pointer(area) {
            editor.across -= ui.input(|input| input.smooth_scroll_delta.x);
        }
        editor.across = editor.across.clamp(0.0, editor.reach);
        let sync = Sync::new(editor.merge.rows(editor.show_base), ROW);
        let mut scroll = ScrollArea::vertical()
            .id_salt("conflict-rows")
            .auto_shrink([false, false]);
        if let Some(offset) = editor.wanted_scroll(&sync, height) {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        scroll.show_viewport(&mut ui, |ui, viewport| {
            ui.set_height(sync.height());
            let area = Rect::from_min_size(
                ui.max_rect().min + vec2(0.0, viewport.top()),
                vec2(ui.available_width(), viewport.height()),
            );
            self.columns_at(ui, editor, &sync, (area, viewport.top()), clicks);
        });
    }

    /// The texts in `area`, with the merge scrolled this far.
    fn columns_at(
        &mut self,
        ui: &mut Ui,
        editor: &mut Editor,
        sync: &Sync<4>,
        (area, scroll): (Rect, f32),
        clicks: &mut Vec<Click>,
    ) {
        let view = area.height();
        let offsets = Column::ALL.map(|column| sync.offset(column as usize, scroll, view));
        editor.seen = Some(Seen {
            scroll,
            view,
            result: offsets[Column::Result as usize],
        });
        let mut reach: f32 = 0.0;
        let mut changed = false;
        for (column, place) in areas(area, editor.show_base) {
            let side = side(column);
            if let Some(side) = side {
                let left = match side {
                    Side::Local => place.right(),
                    Side::Incoming => place.left() - LINK,
                };
                let between = Rect::from_min_size(pos2(left, area.top()), vec2(LINK, view));
                connect(ui, between, &editor.merge, side, &offsets);
            }
            let offset = offsets[column as usize];
            let count = editor.texts[column as usize].line_count();
            let decorations = decorations(&editor.merge, column, &lines_in(offset, view, count));
            let part = Part {
                name: column as usize,
                area: place,
                columns: &gutter_columns(column),
                offset: vec2(editor.across, offset),
                room: vec2(editor.reach, sync.height()),
                decorations: &decorations,
                blanks: false,
            };
            let drawn = if column == Column::Result {
                self.draw_result(ui, editor, &part)
            } else {
                let buttons = side.map_or_else(Vec::new, |side| buttons(&editor.merge, side));
                let marks: Vec<Mark> = buttons.iter().map(|(mark, _)| mark.clone()).collect();
                let text = &mut editor.texts[column as usize];
                let drawn = self.draw_part(ui, &part, |app, ui, look| {
                    app.draw_reader(ui, text_id(column), text, &marks, look)
                });
                name_text(&drawn, column);
                clicks.extend(
                    side.zip(drawn.edit.gutter)
                        .and_then(|(side, event)| pressed(event, &buttons, side)),
                );
                drawn
            };
            reach = reach.max(drawn.reach);
            editor.follow_scroll(ui.ctx(), sync, column, (part.offset, drawn.moved));
            changed |= column == Column::Result && drawn.edit.changed;
        }
        editor.reach = reach;
        if changed {
            // The rows are worked out again for the next frame.
            editor.follow_result();
            ui.ctx().request_repaint();
        }
        editor.follow_caret_chunk();
    }

    /// The result, which is edited.
    fn draw_result(&mut self, ui: &mut Ui, editor: &mut Editor, part: &Part<'_>) -> Drawn {
        let ctx = ui.ctx().clone();
        let id = text_id(Column::Result);
        let text = &mut editor.texts[Column::Result as usize];
        let caret = std::mem::take(&mut editor.caret);
        if caret != CaretMove::None {
            refresh_folds(&ctx, id, text);
            let cursor = text.view.cursor;
            set_editor_selection(&ctx, id, &text.view.folds, cursor, cursor);
        }
        if caret == CaretMove::Focused {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        let ready = self.prepare_apart(&ctx, id, text);
        let drawn = self.draw_part(ui, part, |app, ui, look| {
            app.draw_apart(ui, text, &ready, look)
        });
        name_text(&drawn, Column::Result);
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Body, Labels, View};
    use super::*;
    use crate::diff_view::Whitespace;
    use crate::git::operation::Conflict;
    use crate::{RunUiQuiet, tools};
    use egui::{Context, Event as Input, Key, Modifiers, Pos2};
    use std::io;

    /// The app with a merge open, driven frame by frame.
    struct Harness {
        ctx: Context,
        app: App,
        time: f64,
        _project: tempfile::TempDir,
    }

    impl Harness {
        fn new(base: &str, local: &str, incoming: &str) -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            let ctx = Context::default();
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.open_project(project.path(), &ctx);
            let path = Path::new("notes.txt");
            let merge = Merge::new(base, local, incoming, Whitespace::Keep);
            app.conflict = Some(View {
                root: project.path().to_path_buf(),
                task: None,
                path: path.to_path_buf(),
                kind: Conflict::BothModified,
                labels: Labels::default(),
                format: crate::Format::default(),
                body: Body::Text(Box::new(Editor::new(merge, path))),
            });
            app.show_tool(tools::Tool::Conflicts);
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
                let ctx = ui.ctx().clone();
                app.shortcuts(&ctx);
                app.workbench(ui);
                app.conflict_window(&ctx);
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

        fn editor(&mut self) -> &mut Editor {
            match self.app.conflict.as_mut().map(|view| &mut view.body) {
                Some(Body::Text(editor)) => editor,
                _ => panic!("the merge is open"),
            }
        }

        /// How far below the top of the texts a line of a column is.
        fn height(&mut self, column: Column, line: usize) -> f32 {
            let editor = self.editor();
            let seen = editor.seen.expect("a frame was drawn");
            let sync = Sync::new(editor.merge.rows(editor.show_base), ROW);
            line as f32 * ROW - sync.offset(column as usize, seen.scroll, seen.view)
        }
    }

    fn lines(range: Range<usize>, name: &str) -> String {
        range.fold(String::new(), |text, line| format!("{text}{name} {line}\n"))
    }

    /// A hundred lines; each side puts another count of new ones after the fiftieth.
    fn long_conflict() -> io::Result<Harness> {
        let (before, after) = (lines(0..50, "a"), lines(50..100, "a"));
        let with = |new: &str| format!("{before}{new}{after}");
        Harness::new(
            &with(""),
            &with(&lines(0..40, "local")),
            &with(&lines(0..10, "incoming")),
        )
    }

    #[test]
    fn a_conflict_comes_to_the_same_height_in_every_column() -> io::Result<()> {
        let mut harness = long_conflict()?;
        let [local, result, incoming] =
            [Column::Local, Column::Result, Column::Incoming].map(|side| harness.height(side, 50));
        assert!((local - result).abs() < 1.0, "{local} and {result}");
        assert!((local - incoming).abs() < 1.0, "{local} and {incoming}");
        assert!(local > 0.0, "{local}");
        Ok(())
    }

    #[test]
    fn the_result_stays_in_place_when_a_change_is_applied() -> io::Result<()> {
        let mut harness = long_conflict()?;
        let before = harness.height(Column::Result, 45);
        harness.editor().change(|merge| merge.apply(1, Side::Local));
        harness.settle();
        let after = harness.height(Column::Result, 45);
        assert!((before - after).abs() < 1.0, "{before} and {after}");
        Ok(())
    }

    #[test]
    fn typing_goes_to_the_chunk_of_the_caret_and_the_view_follows() -> io::Result<()> {
        let mut harness = long_conflict()?;
        harness
            .editor()
            .change(|merge| merge.apply(1, Side::Incoming));
        harness.settle();
        let start = lines(0..50, "a").chars().count();
        let editor = harness.editor();
        editor.texts[Column::Result as usize].view.cursor = start;
        editor.caret = CaretMove::Focused;
        editor.scroll_to = Some(0.0);
        harness.settle();
        harness.frame(vec![Input::Text("X".into())]);
        harness.settle();
        let editor = harness.editor();
        assert_eq!(editor.merge.result_chunk(1)[0], "Xincoming 0");
        assert_eq!(editor.merge.state(1), State::Edited);
        let view = editor.seen.expect("a frame was drawn").view;
        for _ in 0..40 {
            harness.key(Key::ArrowDown);
        }
        let caret = harness.editor().texts[Column::Result as usize]
            .cursor_position()
            .line;
        assert_eq!(caret, 90);
        let at = harness.height(Column::Result, caret);
        assert!((0.0..=view - ROW).contains(&at), "{at} of {view}");
        Ok(())
    }

    #[test]
    fn buttons_of_changes_at_the_end_are_on_lines_of_their_own() {
        let merge = Merge::new("a\nb\nc\nd\n", "a\nc\n", "a\nb\nc\nd\n", Whitespace::Keep);
        let buttons = buttons(&merge, Side::Local);
        let lines: Vec<_> = buttons.iter().map(|(mark, _)| mark.line).collect();
        assert_eq!(lines, [1, 2]);
        let event = Event::Action {
            line: 2,
            action: APPLY,
        };
        assert!(matches!(
            pressed(event, &buttons, Side::Local),
            Some(Click::Apply(3, Side::Local))
        ));
    }
}
