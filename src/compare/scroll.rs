//! Keeps the sides of a comparison opposite each other while they scroll.
//!
//! The comparison scrolls over the rows of its alignment, and each side follows with its own
//! text. A row that only some sides have moves only those, so a side waits while the lines it
//! lacks go by. What meets a third of the way down the view, the anchor, is always the same
//! row on every side.

/// The part of the view above the anchor.
const ANCHOR: f32 = 1.0 / 3.0;
/// Offsets closer than this are the same place, in points.
const SAME: f32 = 0.01;

/// Where each side is for a position of the comparison's scroll. All distances are in points.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sync<const SIDES: usize> {
    row_height: f32,
    /// How many lines of each side come before each row, and before the end.
    above: Vec<[usize; SIDES]>,
}

impl<const SIDES: usize> Sync<SIDES> {
    /// Each row says which of the sides have a line in it.
    pub(crate) fn new(rows: impl IntoIterator<Item = [bool; SIDES]>, row_height: f32) -> Self {
        let mut lines = [0; SIDES];
        let mut above = vec![lines];
        for row in rows {
            for (count, present) in lines.iter_mut().zip(row) {
                *count += usize::from(present);
            }
            above.push(lines);
        }
        Self { row_height, above }
    }

    /// The height of the whole comparison.
    pub(crate) fn height(&self) -> f32 {
        self.above.len().saturating_sub(1) as f32 * self.row_height
    }

    /// The furthest scroll of a view this high.
    fn furthest(&self, view: f32) -> f32 {
        (self.height() - view).max(0.0)
    }

    /// How far the text of a side is scrolled.
    pub(crate) fn offset(&self, side: usize, scroll: f32, view: f32) -> f32 {
        let anchor = view * ANCHOR;
        (self.above(side, scroll + anchor) - anchor).max(0.0)
    }

    /// The height of a side's lines before `y` of the comparison.
    fn above(&self, side: usize, y: f32) -> f32 {
        let height = self.height();
        let lines = |row: usize| self.above[row][side] as f32 * self.row_height;
        if y >= height {
            return lines(self.above.len() - 1) + y - height;
        }
        let row = super::row_at(y / self.row_height);
        let into = y - row as f32 * self.row_height;
        let has_line = self.above[row + 1][side] > self.above[row][side];
        lines(row) + if has_line { into } else { 0.0 }
    }

    /// The scroll that brings a row to the anchor, where every side has it.
    pub(crate) fn scroll_to_row(&self, row: usize, view: f32) -> f32 {
        (row as f32 * self.row_height - view * ANCHOR).clamp(0.0, self.furthest(view))
    }

    /// The scroll closest to `scroll` that puts the text of a side at `offset`.
    pub(crate) fn scroll_for(&self, side: usize, offset: f32, scroll: f32, view: f32) -> f32 {
        let scroll = scroll.clamp(0.0, self.furthest(view));
        let now = self.offset(side, scroll, view);
        if (now - offset).abs() < SAME {
            return scroll;
        }
        // A side never scrolls back while the comparison goes on, so its place can be halved.
        let down = offset > now;
        let (mut near, mut far) = (scroll, if down { self.furthest(view) } else { 0.0 });
        for _ in 0..32 {
            let middle = f32::midpoint(near, far);
            let at = self.offset(side, middle, view);
            let reached = if down {
                at >= offset - SAME
            } else {
                at <= offset + SAME
            };
            if reached {
                far = middle;
            } else {
                near = middle;
            }
        }
        far
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Side, align};
    use super::*;
    use crate::diff_view::Whitespace;

    const ROW: f32 = 10.0;
    const VIEW: f32 = 90.0;

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.1, "{a} is not {b}");
    }

    /// Twenty lines on both sides, with `count` more on one of them after the tenth.
    fn texts(count: usize) -> (String, String) {
        let same: Vec<String> = (0..20).map(|line| format!("line {line}")).collect();
        let mut longer = same.clone();
        longer.splice(10..10, (0..count).map(|line| format!("new {line}")));
        (same.join("\n"), longer.join("\n"))
    }

    fn sync(left: &str, right: &str) -> Sync<2> {
        let rows = align(left, right, Whitespace::Keep).rows;
        Sync::new(rows.iter().map(super::super::Pair::sides), ROW)
    }

    #[test]
    fn sides_without_differences_scroll_together() {
        let (text, _) = texts(0);
        let sync = sync(&text, &text);
        for scroll in [0.0, 25.0, 110.0] {
            near(sync.offset(Side::Left as usize, scroll, VIEW), scroll);
            near(sync.offset(Side::Right as usize, scroll, VIEW), scroll);
        }
    }

    #[test]
    fn a_side_waits_while_lines_it_lacks_go_by() {
        let (short, long) = texts(8);
        let sync = sync(&short, &long);
        // The new lines start at the anchor, 30 points down.
        near(sync.offset(Side::Left as usize, 70.0, VIEW), 70.0);
        near(sync.offset(Side::Left as usize, 120.0, VIEW), 70.0);
        near(sync.offset(Side::Right as usize, 120.0, VIEW), 120.0);
        near(sync.offset(Side::Left as usize, 160.0, VIEW), 80.0);
    }

    #[test]
    fn every_line_of_both_sides_can_be_seen() {
        let (short, long) = texts(30);
        for (left, right) in [(&short, &long), (&long, &short)] {
            let sync = sync(left, right);
            let last = sync.furthest(VIEW);
            for (side, text) in [(Side::Left, left), (Side::Right, right)] {
                for line in 0..text.split('\n').count() {
                    let top = line as f32 * ROW;
                    let seen = (0..=super::super::row_at(last)).any(|scroll| {
                        let at = top - sync.offset(side as usize, scroll as f32, VIEW);
                        (0.0..=VIEW - ROW).contains(&at)
                    });
                    assert!(seen, "line {line} of {side:?}");
                }
            }
        }
    }

    #[test]
    fn the_nearest_scroll_for_an_offset_is_found_in_both_directions() {
        let (short, long) = texts(8);
        let sync = sync(&short, &long);
        // The left side is at 70 all the way from 70 to 150.
        near(sync.scroll_for(Side::Left as usize, 70.0, 20.0, VIEW), 70.0);
        near(
            sync.scroll_for(Side::Left as usize, 70.0, 180.0, VIEW),
            150.0,
        );
        near(
            sync.scroll_for(Side::Left as usize, 70.0, 100.0, VIEW),
            100.0,
        );
        near(
            sync.scroll_for(Side::Right as usize, 9999.0, 0.0, VIEW),
            sync.furthest(VIEW),
        );
        near(sync.scroll_for(Side::Right as usize, 0.0, 100.0, VIEW), 0.0);
    }

    #[test]
    fn a_change_comes_to_the_anchor_on_both_sides() {
        let (short, long) = texts(8);
        let sync = sync(&short, &long);
        let scroll = sync.scroll_to_row(10, VIEW);
        near(
            100.0 - sync.offset(Side::Left as usize, scroll, VIEW),
            VIEW * ANCHOR,
        );
        near(
            100.0 - sync.offset(Side::Right as usize, scroll, VIEW),
            VIEW * ANCHOR,
        );
    }

    #[test]
    fn a_comparison_that_fits_the_view_does_not_scroll() {
        let sync = sync("a\nb", "a\nx\nb");
        near(sync.offset(Side::Right as usize, 0.0, VIEW), 0.0);
        near(sync.scroll_to_row(1, VIEW), 0.0);
    }
}
