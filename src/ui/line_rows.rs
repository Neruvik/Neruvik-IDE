//! Where each line of text sits in a laid-out galley. A line that wraps spans several
//! rows, so the gutter and the line highlight cannot assume one row per line.

use eframe::egui::Galley;

/// The vertical extent of every line, from the galley's top.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LineRows {
    spans: Vec<(f32, f32)>,
    row_height: f32,
}

impl LineRows {
    pub(crate) fn new(galley: &Galley, row_height: f32) -> Self {
        Self::from_rows(
            galley
                .rows
                .iter()
                .map(|row| (row.rect().top(), row.rect().bottom(), row.ends_with_newline)),
            row_height,
        )
    }

    /// Rows given as top, bottom and whether a line break ends the row.
    pub(crate) fn from_rows(
        rows: impl IntoIterator<Item = (f32, f32, bool)>,
        row_height: f32,
    ) -> Self {
        let mut spans = Vec::new();
        let mut open: Option<(f32, f32)> = None;
        for (top, bottom, ends) in rows {
            let (start, _) = open.unwrap_or((top, bottom));
            open = Some((start, bottom));
            if ends {
                spans.extend(open.take());
            }
        }
        spans.extend(open);
        Self { spans, row_height }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.spans.len()
    }

    /// Top and bottom of a line; one past the last continues below it.
    pub(crate) fn span(&self, line: usize) -> (f32, f32) {
        self.spans.get(line).copied().unwrap_or_else(|| {
            let end = self.spans.last().map_or(0.0, |span| span.1);
            let extra = (line + 1).saturating_sub(self.spans.len()) as f32;
            (
                end + (extra - 1.0) * self.row_height,
                end + extra * self.row_height,
            )
        })
    }

    /// The first row's middle, where a line's number and marks sit.
    pub(crate) fn first_center(&self, line: usize) -> f32 {
        self.span(line).0 + self.row_height / 2.0
    }

    /// The line at `y`; below the text it is the last one.
    pub(crate) fn line_at(&self, y: f32) -> usize {
        self.spans
            .partition_point(|span| span.1 <= y)
            .min(self.spans.len().saturating_sub(1))
    }

    /// The lines that reach into `top..bottom`.
    pub(crate) fn visible(&self, top: f32, bottom: f32) -> std::ops::Range<usize> {
        let first = self.spans.partition_point(|span| span.1 <= top);
        let last = self.spans.partition_point(|span| span.0 < bottom);
        first..last.max(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(layout: &[(f32, f32, bool)]) -> LineRows {
        LineRows::from_rows(layout.iter().copied(), 10.0)
    }

    #[test]
    fn a_wrapped_line_spans_all_its_rows() {
        let lines = rows(&[
            (0.0, 10.0, false),
            (10.0, 20.0, true),
            (20.0, 30.0, true),
            (30.0, 40.0, false),
        ]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines.span(0), (0.0, 20.0));
        assert_eq!(lines.span(1), (20.0, 30.0));
        assert_eq!(lines.span(2), (30.0, 40.0));
    }

    #[test]
    fn a_trailing_empty_line_has_its_own_row() {
        let lines = rows(&[(0.0, 10.0, true), (10.0, 20.0, false)]);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines.span(1), (10.0, 20.0));
    }

    #[test]
    fn lines_are_found_by_height() {
        let lines = rows(&[(0.0, 10.0, false), (10.0, 20.0, true), (20.0, 30.0, false)]);
        assert_eq!(lines.line_at(5.0), 0);
        assert_eq!(lines.line_at(15.0), 0);
        assert_eq!(lines.line_at(25.0), 1);
        assert_eq!(lines.line_at(500.0), 1);
        assert_eq!(lines.line_at(-5.0), 0);
    }

    #[test]
    fn the_visible_lines_are_those_reaching_the_viewport() {
        let lines = rows(&[(0.0, 10.0, false), (10.0, 20.0, true), (20.0, 30.0, true)]);
        assert_eq!(lines.visible(12.0, 25.0), 0..2);
        assert_eq!(lines.visible(20.0, 30.0), 1..2);
        assert_eq!(lines.visible(100.0, 200.0), 2..2);
    }

    #[test]
    fn a_line_past_the_end_continues_below_it() {
        let lines = rows(&[(0.0, 10.0, true)]);
        assert_eq!(lines.span(1), (10.0, 20.0));
        assert!((lines.first_center(0) - 5.0).abs() < f32::EPSILON);
    }

    #[test]
    fn no_rows_means_no_lines() {
        let lines = rows(&[]);
        assert_eq!(lines.len(), 0);
        assert_eq!(lines.line_at(3.0), 0);
        assert_eq!(lines.visible(0.0, 50.0), 0..0);
    }
}
