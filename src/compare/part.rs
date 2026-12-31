//! One of the texts of a comparison or of a merge: an editor with a gutter of its own, scrolled
//! from outside so that it stays opposite the others.

use super::row_at;
use crate::theme::text;
use crate::ui::editor::{Edit, Look, Margin, TEXT_TOP};
use crate::{App, FontId, Ui};
use egui::{Pos2, Rect, ScrollArea, Vec2, pos2, vec2};
use neruvik_editor::gutter::{Columns, Decoration, EDGE, Side};
use std::ops::Range;

pub(crate) const ROW: f32 = 20.0;
/// The room between two texts, where a change of one meets that of the other.
pub(crate) const LINK: f32 = 28.0;
/// The widths of the gutter's columns.
pub(crate) const NUMBERS: f32 = 42.0;
pub(crate) const BUTTONS: f32 = 32.0;
/// Points between a text and what is left of it.
const TEXT_LEFT: f32 = 6.0;
/// Room after the longest line when the texts are scrolled to their right end.
const TEXT_RIGHT: f32 = 40.0;

/// A text to draw, and where.
pub(crate) struct Part<'a> {
    /// Tells its scroll area from those of the others.
    pub(crate) name: usize,
    pub(crate) area: Rect,
    pub(crate) columns: &'a Columns,
    /// How far the text is scrolled.
    pub(crate) offset: Vec2,
    /// How far it can be scrolled, at least.
    pub(crate) room: Vec2,
    pub(crate) decorations: &'a [Decoration],
    pub(crate) blanks: bool,
}

/// What came of drawing one text.
pub(crate) struct Drawn {
    pub(crate) edit: Edit,
    /// Where the text wants to be scrolled to.
    pub(crate) moved: Vec2,
    /// How much wider the text is than its room.
    pub(crate) reach: f32,
}

impl Part<'_> {
    /// The places of the text and of the gutter.
    fn layout(&self) -> (Rect, Rect) {
        let (mut code, mut beside) = (self.area, self.area);
        match self.columns.side() {
            Side::Right => {
                code.max.x = (code.max.x - self.columns.width()).max(code.min.x);
                beside.min.x = code.max.x;
            }
            Side::Left => {
                code.min.x = (code.min.x + self.columns.width()).min(code.max.x);
                beside.max.x = code.min.x;
            }
        }
        (code, beside)
    }
}

impl App {
    /// One text with its gutter; `draw` draws the editor in it.
    pub(crate) fn draw_part(
        &mut self,
        ui: &mut Ui,
        part: &Part<'_>,
        draw: impl FnOnce(&mut Self, &mut Ui, &Look<'_>) -> Edit,
    ) -> Drawn {
        let (code, beside) = part.layout();
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(part.area));
        ui.set_clip_rect(part.area.intersect(ui.clip_rect()));
        let look = Look {
            font: FontId::monospace(text::CODE),
            row_height: ROW,
            margin: Margin::Beside(part.columns, beside.intersect(ui.clip_rect())),
            current_line: false,
            wrap: false,
            decorations: part.decorations,
            blanks: part.blanks,
            block: None,
        };
        let start = code.min - vec2(0.0, TEXT_TOP);
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(start, code.max)));
        child.set_clip_rect(code.intersect(ui.clip_rect()));
        let output = ScrollArea::both()
            .id_salt(("compare-text", part.name))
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

/// The lines of a text in the part of it this far down and this high.
pub(crate) fn lines_in(offset: f32, view: f32, count: usize) -> Range<usize> {
    let first = row_at(offset / ROW).min(count);
    first..row_at(((offset + view) / ROW).ceil()).clamp(first, count)
}

/// The corners of what joins the lines of a change in the text left of `area` with those in the
/// text right of it, when it is in view. Each text is given with how far it is scrolled.
pub(crate) fn link(
    area: Rect,
    (left, left_offset): (&Range<usize>, f32),
    (right, right_offset): (&Range<usize>, f32),
) -> Option<Vec<Pos2>> {
    // An edge without lines is as thick as it is drawn beside the text.
    let span = |lines: &Range<usize>, offset: f32| {
        let y = |line: usize| area.top() + line as f32 * ROW - offset;
        if lines.is_empty() {
            (y(lines.start) - EDGE / 2.0, y(lines.start) + EDGE / 2.0)
        } else {
            (y(lines.start), y(lines.end))
        }
    };
    let (left, right) = (span(left, left_offset), span(right, right_offset));
    let seen = left.0.min(right.0) <= area.bottom() && left.1.max(right.1) >= area.top();
    seen.then(|| {
        vec![
            pos2(area.left(), left.0),
            pos2(area.right(), right.0),
            pos2(area.right(), right.1),
            pos2(area.left(), left.1),
        ]
    })
}
