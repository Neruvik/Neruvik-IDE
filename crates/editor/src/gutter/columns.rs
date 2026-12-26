//! Which columns a gutter has, where they sit, and what a point in them hits.
//!
//! Positions are measured from the gutter's outer edge, the one away from the text, so the
//! same layout serves a gutter on either side.

use std::ops::Range;

use super::{Event, Fold, Mark, Place};

/// Points from the start of the line column to the middle of a mark at its edge.
const EDGE_MARK: f32 = 5.0;
/// How far from the start of the line column a click still hits a mark at its edge.
const EDGE_REACH: f32 = 10.0;
/// Points from the start of the line column to the middle of a mark beside the number,
/// such as a breakpoint.
pub const LINE_MARK: f32 = 15.0;
/// The width of the column of the fold arrows.
pub const FOLDS_WIDTH: f32 = 16.0;
/// The width of the column of the marks drawn as buttons.
pub const BUTTONS_WIDTH: f32 = 17.0;

/// The side of the text a gutter stands on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Left,
    Right,
}

/// Names a column that only holds marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColumnId(pub &'static str);

/// One column of a gutter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Column {
    /// The line numbers. Marks at the edge and beside the number share the column.
    Numbers { width: f32 },
    /// The column of the line numbers while they are hidden: only its marks.
    Strip { width: f32 },
    /// Marks drawn as buttons. Without this column they sit at the inner end of the
    /// line column.
    Buttons,
    /// The arrows that fold and open blocks.
    Folds,
    /// Marks placed in it by its name.
    Marks { id: ColumnId, width: f32 },
}

impl Column {
    fn width(self) -> f32 {
        match self {
            Self::Numbers { width } | Self::Strip { width } | Self::Marks { width, .. } => width,
            Self::Buttons => BUTTONS_WIDTH,
            Self::Folds => FOLDS_WIDTH,
        }
    }
}

/// The columns of a gutter, from its outer edge towards the text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns {
    side: Side,
    annotations: Option<f32>,
    inner: Vec<Column>,
}

impl Columns {
    pub fn new(side: Side, columns: Vec<Column>) -> Self {
        Self {
            side,
            annotations: None,
            inner: columns,
        }
    }

    /// Adds a column of annotations, such as Git blame, outside of all the others.
    #[must_use]
    pub fn with_annotations(mut self, width: f32) -> Self {
        self.annotations = Some(width);
        self
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// The room the whole gutter takes beside the text.
    pub fn width(&self) -> f32 {
        self.annotations_width() + self.inner.iter().map(|column| column.width()).sum::<f32>()
    }

    pub(super) fn annotations_width(&self) -> f32 {
        self.annotations.unwrap_or_default()
    }

    /// The first column `wanted` picks, as distances from the outer edge.
    fn span(&self, wanted: impl Fn(Column) -> bool) -> Option<Range<f32>> {
        let mut start = self.annotations_width();
        for &column in &self.inner {
            let end = start + column.width();
            if wanted(column) {
                return Some(start..end);
            }
            start = end;
        }
        None
    }

    /// The column of the line numbers, shown or not.
    pub(super) fn line_span(&self) -> Option<Range<f32>> {
        self.span(|column| matches!(column, Column::Numbers { .. } | Column::Strip { .. }))
    }

    pub(super) fn numbers_span(&self) -> Option<Range<f32>> {
        self.span(|column| matches!(column, Column::Numbers { .. }))
    }

    pub(super) fn folds_span(&self) -> Option<Range<f32>> {
        self.span(|column| column == Column::Folds)
    }

    /// The column of the marks named `name`.
    pub(super) fn marks_span(&self, name: ColumnId) -> Option<Range<f32>> {
        self.span(|column| matches!(column, Column::Marks { id, .. } if id == name))
    }

    /// The part of the gutter that belongs to a mark at `place`: its middle, and where a
    /// click hits it. Nothing when the gutter has no column for it.
    fn place(&self, place: Place) -> Option<(f32, Range<f32>)> {
        let middle = |span: Range<f32>| (f32::midpoint(span.start, span.end), span);
        match place {
            Place::Edge => {
                let start = self.line_span()?.start;
                Some((start + EDGE_MARK, start..start + EDGE_REACH))
            }
            Place::Line => {
                let start = self.line_span()?.start;
                Some((
                    start + LINE_MARK,
                    start + EDGE_REACH..start + 2.0 * EDGE_REACH,
                ))
            }
            Place::Button => self
                .span(|column| column == Column::Buttons)
                .or_else(|| {
                    let end = self.line_span()?.end;
                    Some(end - BUTTONS_WIDTH..end)
                })
                .map(middle),
            Place::Column(name) => self.marks_span(name).map(middle),
        }
    }

    /// Where a click hits a mark at `place`.
    pub(super) fn reach(&self, place: Place) -> Option<Range<f32>> {
        self.place(place).map(|(_, reach)| reach)
    }

    /// The middle of a mark at `place`.
    pub(super) fn center(&self, place: Place) -> Option<f32> {
        self.place(place).map(|(center, _)| center)
    }

    /// The mark with an action or a tooltip that a point `offset` into the gutter on `line`
    /// is on; the first one listed wins.
    pub(super) fn mark_at<'a>(
        &self,
        offset: f32,
        line: usize,
        marks: &'a [Mark],
    ) -> Option<&'a Mark> {
        // A click may land a little outside of what it hits.
        let offset = offset.clamp(0.0, self.width());
        marks.iter().find(|mark| {
            mark.line == line
                && (mark.action.is_some() || mark.tooltip.is_some())
                && self
                    .place(mark.place)
                    .is_some_and(|(_, reach)| reach.contains(&offset))
        })
    }

    /// What a click `offset` into the gutter on `line` means.
    pub(super) fn hit(
        &self,
        offset: f32,
        line: usize,
        marks: &[Mark],
        fold: Option<Fold>,
    ) -> Event {
        let on_arrow = self.folds_span().is_some_and(|span| {
            let offset = offset.clamp(0.0, self.width());
            offset > span.start && offset <= span.end
        });
        if on_arrow && fold.is_some() {
            return Event::Fold { line };
        }
        match self
            .mark_at(offset, line, marks)
            .and_then(|mark| mark.action)
        {
            Some(action) => Event::Action { line, action },
            None => Event::Line { line },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ActionId, ColorRole, Icon};
    use super::*;

    const RUN: ActionId = ActionId("run");
    const STAGE: ActionId = ActionId("stage");
    const STAGES: ColumnId = ColumnId("stages");

    fn mark(line: usize, place: Place, action: Option<ActionId>) -> Mark {
        Mark {
            line,
            icon: Icon::Glyph("▶"),
            role: ColorRole::Muted,
            place,
            tooltip: None,
            action,
        }
    }

    fn numbers() -> Columns {
        Columns::new(
            Side::Left,
            vec![
                Column::Numbers { width: 40.0 },
                Column::Buttons,
                Column::Folds,
            ],
        )
    }

    #[test]
    fn columns_follow_each_other_from_the_outer_edge() {
        let columns = numbers();
        assert_eq!(columns.numbers_span(), Some(0.0..40.0));
        assert_eq!(columns.center(Place::Button), Some(48.5));
        assert_eq!(columns.folds_span(), Some(57.0..73.0));
        assert!((columns.width() - 73.0).abs() < f32::EPSILON);
    }

    #[test]
    fn annotations_move_the_other_columns_inwards() {
        let columns = numbers().with_annotations(100.0);
        assert_eq!(columns.numbers_span(), Some(100.0..140.0));
        assert_eq!(columns.center(Place::Edge), Some(105.0));
        assert_eq!(columns.center(Place::Line), Some(115.0));
        assert!((columns.width() - 173.0).abs() < f32::EPSILON);
    }

    #[test]
    fn hidden_numbers_keep_the_marks_and_have_no_number_column() {
        let columns = Columns::new(
            Side::Left,
            vec![Column::Strip { width: 30.0 }, Column::Folds],
        );
        assert_eq!(columns.numbers_span(), None);
        assert_eq!(columns.center(Place::Line), Some(15.0));
        // Without their own column the buttons take the inner end of the strip.
        assert_eq!(columns.center(Place::Button), Some(21.5));
    }

    #[test]
    fn a_mark_without_its_column_has_no_place() {
        assert_eq!(numbers().center(Place::Column(STAGES)), None);
        assert_eq!(
            Columns::new(Side::Left, vec![Column::Folds]).center(Place::Edge),
            None
        );
    }

    #[test]
    fn a_click_on_a_mark_gives_its_action_and_beside_it_the_line() {
        let columns = numbers();
        let marks = [
            mark(2, Place::Edge, Some(RUN)),
            mark(3, Place::Button, Some(RUN)),
        ];
        let run = |line| Event::Action { line, action: RUN };
        assert_eq!(columns.hit(5.0, 2, &marks, None), run(2));
        assert_eq!(columns.hit(-1.0, 2, &marks, None), run(2));
        assert_eq!(columns.hit(10.0, 2, &marks, None), Event::Line { line: 2 });
        assert_eq!(columns.hit(5.0, 1, &marks, None), Event::Line { line: 1 });
        assert_eq!(columns.hit(40.0, 3, &marks, None), run(3));
        assert_eq!(columns.hit(57.0, 3, &marks, None), Event::Line { line: 3 });
    }

    #[test]
    fn a_mark_that_does_nothing_leaves_the_click_to_the_line() {
        let columns = numbers();
        let marks = [mark(0, Place::Line, None)];
        assert_eq!(
            columns.hit(LINE_MARK, 0, &marks, None),
            Event::Line { line: 0 }
        );
        assert_eq!(columns.mark_at(LINE_MARK, 0, &marks), None);
    }

    #[test]
    fn the_arrow_is_hit_only_on_a_line_that_folds() {
        let columns = numbers();
        let click = |offset, fold| columns.hit(offset, 4, &[], fold);
        assert_eq!(click(65.0, Some(Fold::Open)), Event::Fold { line: 4 });
        assert_eq!(click(74.0, Some(Fold::Closed)), Event::Fold { line: 4 });
        assert_eq!(click(65.0, None), Event::Line { line: 4 });
        assert_eq!(click(57.0, Some(Fold::Open)), Event::Line { line: 4 });
    }

    #[test]
    fn an_extra_column_holds_the_marks_that_name_it() {
        let columns = Columns::new(
            Side::Right,
            vec![
                Column::Numbers { width: 40.0 },
                Column::Marks {
                    id: STAGES,
                    width: 20.0,
                },
            ],
        );
        let marks = [mark(0, Place::Column(STAGES), Some(STAGE))];
        assert_eq!(columns.center(Place::Column(STAGES)), Some(50.0));
        assert_eq!(
            columns.hit(59.0, 0, &marks, None),
            Event::Action {
                line: 0,
                action: STAGE
            }
        );
        assert_eq!(columns.hit(39.0, 0, &marks, None), Event::Line { line: 0 });
    }
}
