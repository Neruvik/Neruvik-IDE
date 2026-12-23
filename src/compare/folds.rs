//! Which unchanged lines of a comparison are folded, and what is left of it on screen.
//!
//! A run of lines that both sides share folds on both of them at once. The editors do the
//! folding itself, as they fold code; here is only which lines, and where the others end up.

use super::sides::Line;
use super::{Alignment, Block, Match, Pair, Side};
use crate::folding;
use std::ops::Range;

/// Unchanged lines that stay on screen before and after a change.
const CONTEXT: usize = 3;
/// Fewer lines than this are not worth a fold.
const FEWEST: usize = 4;

/// A folded run, by the lines of the right text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Hidden {
    /// The line before the run, which stays on screen with the fold's marker.
    header: usize,
    last: usize,
    /// The character the run starts at.
    pub(super) at: usize,
}

impl Hidden {
    pub(super) fn new(header: usize, last: usize, at: usize) -> Self {
        Self { header, last, at }
    }

    pub(super) fn holds(&self, line: usize) -> bool {
        self.header < line && line <= self.last
    }

    /// The rows of the run, unless the two sides do not share it all.
    fn rows(&self, alignment: &Alignment, lines: &[Vec<Line>; 2]) -> Option<Range<usize>> {
        let header = lines[1].get(self.header)?.row;
        let rows = header + 1..lines[1].get(self.last)?.row + 1;
        let shared = alignment.rows[header].left.is_some()
            && alignment.rows[header..rows.end].iter().all(unchanged_row)
            && alignment.rows[rows.clone()]
                .iter()
                .any(|row| row.left.is_some());
        shared.then_some(rows)
    }
}

fn unchanged_row(row: &Pair) -> bool {
    row.kind == Match::Same && row.block.is_none()
}

/// The row of the right line that holds a character.
fn row_of(lines: &[Line], at: usize) -> Option<usize> {
    let after = lines.partition_point(|line| line.char <= at);
    lines.get(after.checked_sub(1)?).map(|line| line.row)
}

/// The long runs of unchanged lines, but for those at the characters `opened` and the lines
/// around the characters `keep` of the right text. None when nothing changed at all.
pub(super) fn unchanged(
    alignment: &Alignment,
    lines: &[Vec<Line>; 2],
    opened: &[usize],
    keep: &[usize],
) -> Vec<Hidden> {
    if alignment.blocks.is_empty() {
        return Vec::new();
    }
    let rows = &alignment.rows;
    let mut stops: Vec<bool> = rows.iter().map(|row| !unchanged_row(row)).collect();
    for row in keep.iter().filter_map(|at| row_of(&lines[1], *at)) {
        stops[row] = true;
    }
    let opened: Vec<usize> = opened
        .iter()
        .filter_map(|at| row_of(&lines[1], *at))
        .collect();
    let mut found = Vec::new();
    let mut next = 0;
    while next < rows.len() {
        if stops[next] {
            next += 1;
            continue;
        }
        let end = stops[next..]
            .iter()
            .position(|stop| *stop)
            .map_or(rows.len(), |length| next + length);
        let run = next..end;
        next = end;
        if opened.iter().any(|row| run.contains(row)) {
            continue;
        }
        // The first line of the file has none before it to carry the marker.
        let before = if run.start == 0 { 1 } else { CONTEXT };
        // The last line stays too, so that a selection up to the end takes the run with it.
        let after = if run.end == rows.len() { 1 } else { CONTEXT };
        let mut start = run.start + before;
        let end = run.end.saturating_sub(after);
        while start < end && (rows[start - 1].left.is_none() || rows[start - 1].right.is_none()) {
            start += 1;
        }
        let Some(folded) = rows.get(start..end) else {
            continue;
        };
        let count = |side| folded.iter().filter(|row| row.line(side).is_some()).count();
        if count(Side::Left).min(count(Side::Right)) < FEWEST {
            continue;
        }
        let last = folded.iter().rev().find_map(|row| row.right);
        if let (Some(header), Some(last)) = (rows[start - 1].right, last) {
            found.push(Hidden::new(header, last, lines[1][header + 1].char));
        }
    }
    found
}

/// Those of the runs that are still the same on both sides.
pub(super) fn still_unchanged(
    hidden: &[Hidden],
    alignment: &Alignment,
    lines: &[Vec<Line>; 2],
) -> Vec<Hidden> {
    hidden
        .iter()
        .filter(|hidden| hidden.rows(alignment, lines).is_some())
        .copied()
        .collect()
}

/// The runs as blocks that an editor of a side folds.
pub(super) fn blocks(
    hidden: &[Hidden],
    side: Side,
    alignment: &Alignment,
    lines: &[Vec<Line>; 2],
) -> Vec<folding::Block> {
    hidden
        .iter()
        .filter_map(|hidden| {
            let rows = hidden.rows(alignment, lines)?;
            Some(folding::Block {
                header: alignment.rows[rows.start - 1].line(side)?,
                last: alignment.rows[rows]
                    .iter()
                    .rev()
                    .find_map(|row| row.line(side))?,
                closer: None,
            })
        })
        .collect()
}

/// A line on screen.
#[derive(Clone, Copy, Debug)]
struct Seen {
    line: Line,
    /// Its number in the whole text.
    real: usize,
    /// Where it starts in the text on screen, in characters.
    start: usize,
}

/// What is on screen: the lines that are not folded. Lines and rows are counted as if there
/// were no others.
#[derive(Debug, Default)]
pub(super) struct View {
    rows: Vec<usize>,
    lines: [Vec<Seen>; 2],
    blocks: Vec<Block>,
}

impl View {
    pub(super) fn new(alignment: &Alignment, lines: &[Vec<Line>; 2], hidden: &[Hidden]) -> Self {
        let mut shown = vec![true; alignment.rows.len()];
        for rows in hidden.iter().filter_map(|run| run.rows(alignment, lines)) {
            shown[rows].fill(false);
        }
        let lines = [Side::Left, Side::Right].map(|side| {
            let lines = &lines[side as usize];
            let mut start = 0;
            let mut seen = Vec::new();
            for (real, line) in lines.iter().enumerate() {
                if shown[line.row] {
                    seen.push(Seen {
                        line: *line,
                        real,
                        start,
                    });
                    start += lines.get(real + 1).map_or(0, |next| next.char - line.char);
                }
            }
            seen
        });
        let mut view = Self {
            rows: (0..shown.len()).filter(|row| shown[*row]).collect(),
            lines,
            blocks: Vec::new(),
        };
        let blocks = alignment.blocks.iter().map(|block| {
            let on_screen = |side| {
                let lines: &Range<usize> = block.lines(side);
                view.display_line(side, lines.start)..view.display_line(side, lines.end)
            };
            Block {
                first_row: view.rows.partition_point(|row| *row < block.first_row),
                left: on_screen(Side::Left),
                right: on_screen(Side::Right),
            }
        });
        let blocks = blocks.collect();
        view.blocks = blocks;
        view
    }

    pub(super) fn rows<'a>(&'a self, alignment: &'a Alignment) -> impl Iterator<Item = &'a Pair> {
        self.rows.iter().map(|row| &alignment.rows[*row])
    }

    /// The changes, by the lines and rows on screen.
    pub(super) fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub(super) fn line_count(&self, side: Side) -> usize {
        self.lines[side as usize].len()
    }

    /// A line on screen, and where it starts in the text there, in characters.
    pub(super) fn line(&self, side: Side, at: usize) -> (&Line, usize) {
        let seen = &self.lines[side as usize][at];
        (&seen.line, seen.start)
    }

    /// Where a line of the whole text is on screen; for a folded one, the line after its run.
    pub(super) fn display_line(&self, side: Side, real: usize) -> usize {
        self.lines[side as usize].partition_point(|seen| seen.real < real)
    }

    /// The line of the whole text that is on screen as this one.
    pub(super) fn real_line(&self, side: Side, at: usize) -> usize {
        let lines = &self.lines[side as usize];
        lines.get(at).or(lines.last()).map_or(0, |seen| seen.real)
    }
}

#[cfg(test)]
mod tests {
    use super::super::sides::tests::whole;
    use super::*;

    /// The headers and last lines of the runs that fold, given the opened and the kept places.
    fn runs(left: &str, right: &str, opened: &[usize], keep: &[usize]) -> Vec<(usize, usize)> {
        let (alignment, lines) = whole(left, right);
        unchanged(&alignment, &lines, opened, keep)
            .iter()
            .map(|run| (run.header, run.last))
            .collect()
    }

    fn numbered(count: usize) -> Vec<String> {
        (0..count).map(|line| format!("{line:02}")).collect()
    }

    #[test]
    fn three_lines_stay_around_a_change() {
        let left = numbered(30);
        let mut right = left.clone();
        right[12] = "new".into();
        let (left, right) = (left.join("\n"), right.join("\n"));
        assert_eq!(runs(&left, &right, &[], &[]), [(0, 8), (15, 28)]);
        assert_eq!(runs(&left, &right, &[5 * 3], &[]), [(15, 28)], "opened");
        // The caret's line 20 and those around it are worked on.
        let caret = right.find("20").expect("a line");
        assert_eq!(runs(&left, &right, &[], &[caret]), [(0, 8), (23, 28)]);
    }

    #[test]
    fn short_runs_and_equal_texts_do_not_fold() {
        let left = numbered(30).join("\n");
        assert_eq!(runs(&left, &left, &[], &[]), []);
        let mut right = numbered(20);
        right[0] = "x".into();
        // Three lines stay on each side of three others.
        right[10] = "y".into();
        let left = numbered(20).join("\n");
        assert_eq!(runs(&left, &right.join("\n"), &[], &[]), [(13, 18)]);
    }

    #[test]
    fn a_run_is_counted_in_the_lines_of_each_side() {
        let same = numbered(20).join("\n");
        let right = format!("new\nnewer\n{same}");
        let (alignment, lines) = whole(&same, &right);
        let hidden = unchanged(&alignment, &lines, &[], &[]);
        let spans = |side| -> Vec<_> {
            let blocks = blocks(&hidden, side, &alignment, &lines);
            blocks.iter().map(|b| (b.header, b.last)).collect()
        };
        assert_eq!(spans(Side::Left), [(2, 18)]);
        assert_eq!(spans(Side::Right), [(4, 20)]);
        let view = View::new(&alignment, &lines, &hidden);
        assert_eq!(view.line_count(Side::Left), 4);
        assert_eq!(view.line_count(Side::Right), 6);
        assert_eq!(view.display_line(Side::Right, 21), 5);
        assert_eq!(view.real_line(Side::Right, 5), 21);
    }
}
