//! The model of the 3-way merge editor: the base, the local and the incoming text, cut into
//! chunks that are either the same everywhere or changed on one side, on both sides the same
//! way, or on both sides differently (a conflict).
//!
//! The result is plain text the person can edit. The chunks only remember which lines of the
//! result are theirs (`bounds`), so applying a change from a side, reverting it, or typing in
//! the result all work on the same text, and what a chunk looks like (open, taken from the left,
//! from the right, from both, edited) is read from the text rather than stored.

use crate::diff_view::Whitespace;
use crate::proposal;
use std::ops::Range;

/// What the three sides did to the lines of a chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// All three sides have the same lines.
    Equal,
    /// Only the local side changed them.
    Local,
    /// Only the incoming side changed them.
    Incoming,
    /// Both sides changed them the same way.
    Same,
    /// Both sides changed them, differently.
    Conflict,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Local,
    Incoming,
}

/// A run of lines of the base with the lines of each side that belong to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub kind: Kind,
    pub base: Range<usize>,
    pub local: Range<usize>,
    pub incoming: Range<usize>,
}

/// What the result holds in a changed chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// The base lines: nothing taken yet.
    Open,
    Local,
    Incoming,
    /// Both sides, one below the other.
    Both,
    /// Something else, typed by the person.
    Edited,
}

/// How a change looks: the colours of the legend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Look {
    Changed,
    Added,
    Deleted,
    Conflict,
}

/// Which changes "Apply non-conflicting changes" takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Which {
    All,
    Local,
    Incoming,
}

/// A row of the three columns: a line of each, or a gap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row {
    pub chunk: usize,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct Merge {
    base: Vec<String>,
    local: Vec<String>,
    incoming: Vec<String>,
    result: Vec<String>,
    /// Where each chunk starts in the result, and the result's length at the end.
    bounds: Vec<usize>,
    chunks: Vec<Chunk>,
    mode: Whitespace,
    /// The files end with a line break.
    final_newline: bool,
}

/// The lines of a text; an empty text has none.
pub fn lines(text: &str) -> Vec<String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').map(str::to_owned).collect()
    }
}

/// A changed stretch of one side against the base.
#[derive(Clone, Debug)]
struct Hunk {
    base: Range<usize>,
    other: Range<usize>,
}

fn keys(lines: &[String], mode: Whitespace) -> Vec<String> {
    lines.iter().map(|line| mode.normalize(line)).collect()
}

fn hunks(base: &[String], other: &[String], mode: Whitespace) -> Vec<Hunk> {
    let (a, b) = (keys(base, mode), keys(other, mode));
    let (a, b): (Vec<&str>, Vec<&str>) = (
        a.iter().map(String::as_str).collect(),
        b.iter().map(String::as_str).collect(),
    );
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<(usize, usize)> = None;
    for op in proposal::operations(&a, &b) {
        match op {
            proposal::Op::Same(_) => {
                if let Some((from_base, from_other)) = open.take() {
                    out.push(Hunk {
                        base: from_base..i,
                        other: from_other..j,
                    });
                }
                i += 1;
                j += 1;
            }
            proposal::Op::Removed(_) => {
                open.get_or_insert((i, j));
                i += 1;
            }
            proposal::Op::Added(_) => {
                open.get_or_insert((i, j));
                j += 1;
            }
        }
    }
    if let Some((from_base, from_other)) = open {
        out.push(Hunk {
            base: from_base..i,
            other: from_other..j,
        });
    }
    out
}

/// A line count as a signed number, to add the changes of a side up.
fn signed(count: usize) -> isize {
    isize::try_from(count).unwrap_or(isize::MAX)
}

fn same_lines(left: &[String], right: &[String], mode: Whitespace) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| mode.normalize(a) == mode.normalize(b))
}

/// Cut the three texts into chunks.
fn cut(base: &[String], local: &[String], incoming: &[String], mode: Whitespace) -> Vec<Chunk> {
    let (a, b) = (hunks(base, local, mode), hunks(base, incoming, mode));
    let (mut ia, mut ib) = (0, 0);
    let mut chunks = Vec::new();
    let (mut at, mut da, mut db) = (0_usize, 0_isize, 0_isize);
    let shift = |value: usize, by: isize| value.saturating_add_signed(by);
    while ia < a.len() || ib < b.len() {
        let first_a = a.get(ia).map(|hunk| hunk.base.start);
        let first_b = b.get(ib).map(|hunk| hunk.base.start);
        let start = match (first_a, first_b) {
            (Some(x), Some(y)) => x.min(y),
            (Some(x), None) | (None, Some(x)) => x,
            (None, None) => break,
        };
        if start > at {
            chunks.push(Chunk {
                kind: Kind::Equal,
                base: at..start,
                local: shift(at, da)..shift(start, da),
                incoming: shift(at, db)..shift(start, db),
            });
        }
        let mut end = start;
        let (mut changed_a, mut changed_b) = (0_isize, 0_isize);
        let (mut has_a, mut has_b) = (false, false);
        loop {
            let mut grew = false;
            while let Some(hunk) = a.get(ia).filter(|hunk| hunk.base.start <= end) {
                end = end.max(hunk.base.end);
                changed_a += signed(hunk.other.len()) - signed(hunk.base.len());
                has_a = true;
                ia += 1;
                grew = true;
            }
            while let Some(hunk) = b.get(ib).filter(|hunk| hunk.base.start <= end) {
                end = end.max(hunk.base.end);
                changed_b += signed(hunk.other.len()) - signed(hunk.base.len());
                has_b = true;
                ib += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        let local_range = shift(start, da)..shift(end, da + changed_a);
        let incoming_range = shift(start, db)..shift(end, db + changed_b);
        let kind = match (has_a, has_b) {
            (true, false) => Kind::Local,
            (false, true) => Kind::Incoming,
            _ if same_lines(
                &local[local_range.clone()],
                &incoming[incoming_range.clone()],
                mode,
            ) =>
            {
                Kind::Same
            }
            _ => Kind::Conflict,
        };
        chunks.push(Chunk {
            kind,
            base: start..end,
            local: local_range,
            incoming: incoming_range,
        });
        da += changed_a;
        db += changed_b;
        at = end;
    }
    if at < base.len() || chunks.is_empty() {
        chunks.push(Chunk {
            kind: Kind::Equal,
            base: at..base.len(),
            local: shift(at, da)..local.len(),
            incoming: shift(at, db)..incoming.len(),
        });
    }
    chunks
}

impl Merge {
    /// Start from the three texts, with the base as the result.
    pub fn new(base: &str, local: &str, incoming: &str, mode: Whitespace) -> Self {
        let (base, local, incoming) = (lines(base), lines(local), lines(incoming));
        let chunks = cut(&base, &local, &incoming, mode);
        let bounds = Self::bounds_of(&chunks);
        Self {
            result: base.clone(),
            base,
            final_newline: true,
            local,
            incoming,
            bounds,
            chunks,
            mode,
        }
    }

    fn bounds_of(chunks: &[Chunk]) -> Vec<usize> {
        let mut bounds: Vec<usize> = chunks.iter().map(|chunk| chunk.base.start).collect();
        bounds.push(chunks.last().map_or(0, |chunk| chunk.base.end));
        bounds
    }

    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    pub fn mode(&self) -> Whitespace {
        self.mode
    }

    /// What the result file ends with: `true` for a line break.
    pub fn set_final_newline(&mut self, newline: bool) {
        self.final_newline = newline;
    }

    pub fn result_range(&self, chunk: usize) -> Range<usize> {
        self.bounds[chunk]..self.bounds[chunk + 1]
    }

    fn side_range(&self, chunk: usize, side: Side) -> Range<usize> {
        match side {
            Side::Local => self.chunks[chunk].local.clone(),
            Side::Incoming => self.chunks[chunk].incoming.clone(),
        }
    }

    pub fn side_chunk(&self, chunk: usize, side: Side) -> &[String] {
        let range = self.side_range(chunk, side);
        match side {
            Side::Local => &self.local[range],
            Side::Incoming => &self.incoming[range],
        }
    }

    pub fn base_chunk(&self, chunk: usize) -> &[String] {
        &self.base[self.chunks[chunk].base.clone()]
    }

    pub fn result_chunk(&self, chunk: usize) -> &[String] {
        &self.result[self.result_range(chunk)]
    }

    /// Whether the side changed the chunk, so that it has something to apply.
    pub fn changes(&self, chunk: usize, side: Side) -> bool {
        matches!(
            (self.chunks[chunk].kind, side),
            (Kind::Local | Kind::Same | Kind::Conflict, Side::Local)
                | (Kind::Incoming | Kind::Same | Kind::Conflict, Side::Incoming)
        )
    }

    pub fn is_conflict(&self, chunk: usize) -> bool {
        self.chunks[chunk].kind == Kind::Conflict
    }

    pub fn conflict_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|chunk| chunk.kind == Kind::Conflict)
            .count()
    }

    /// The changes that are not conflicts.
    pub fn plain_change_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|chunk| matches!(chunk.kind, Kind::Local | Kind::Incoming | Kind::Same))
            .count()
    }

    pub fn unresolved_count(&self) -> usize {
        self.conflicts().filter(|(_, open)| *open).count()
    }

    /// The conflicts in order, each with whether it is still open.
    pub fn conflicts(&self) -> impl Iterator<Item = (usize, bool)> + '_ {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| chunk.kind == Kind::Conflict)
            .map(|(index, _)| (index, self.state(index) == State::Open))
    }

    /// What the result holds in the chunk.
    pub fn state(&self, chunk: usize) -> State {
        let result = self.result_chunk(chunk);
        let local = self.side_chunk(chunk, Side::Local);
        let incoming = self.side_chunk(chunk, Side::Incoming);
        if result == self.base_chunk(chunk) {
            State::Open
        } else if result == local {
            State::Local
        } else if result == incoming {
            State::Incoming
        } else if is_both(result, local, incoming) {
            State::Both
        } else {
            State::Edited
        }
    }

    /// The colour of the chunk in the column of a side, if it changed there.
    pub fn look(&self, chunk: usize, side: Side) -> Option<Look> {
        if !self.changes(chunk, side) {
            return None;
        }
        if self.is_conflict(chunk) {
            return Some(Look::Conflict);
        }
        let (base, other) = (
            self.base_chunk(chunk).len(),
            self.side_chunk(chunk, side).len(),
        );
        Some(match (base, other) {
            (0, _) => Look::Added,
            (_, 0) => Look::Deleted,
            _ => Look::Changed,
        })
    }

    /// The colour of the result column: red while a conflict is open, grey where an open
    /// change would delete lines.
    pub fn result_look(&self, chunk: usize) -> Option<Look> {
        if self.state(chunk) != State::Open {
            return None;
        }
        match self.chunks[chunk].kind {
            Kind::Conflict => Some(Look::Conflict),
            Kind::Local | Kind::Incoming => {
                let side = if self.chunks[chunk].kind == Kind::Local {
                    Side::Local
                } else {
                    Side::Incoming
                };
                (self.look(chunk, side) == Some(Look::Deleted)).then_some(Look::Deleted)
            }
            Kind::Equal | Kind::Same => None,
        }
    }

    /// How many rows the chunk takes: as many as its longest column.
    pub fn height(&self, chunk: usize, with_base: bool) -> usize {
        let mut rows = self
            .side_chunk(chunk, Side::Local)
            .len()
            .max(self.side_chunk(chunk, Side::Incoming).len())
            .max(self.result_range(chunk).len());
        if with_base {
            rows = rows.max(self.base_chunk(chunk).len());
        }
        rows
    }

    /// The rows of all chunks, top to bottom.
    pub fn rows(&self, with_base: bool) -> Vec<Row> {
        (0..self.chunks.len())
            .flat_map(|chunk| {
                (0..self.height(chunk, with_base)).map(move |offset| Row { chunk, offset })
            })
            .collect()
    }

    /// The first row of every chunk, for placing the arrows and for jumping.
    pub fn first_rows(&self, with_base: bool) -> Vec<usize> {
        let mut at = 0;
        (0..self.chunks.len())
            .map(|chunk| {
                let first = at;
                at += self.height(chunk, with_base);
                first
            })
            .collect()
    }

    /// Replace the lines of the chunk in the result.
    fn splice(&mut self, chunk: usize, range: Range<usize>, with: Vec<String>) {
        let delta = signed(with.len()) - signed(range.len());
        self.result.splice(range, with);
        for bound in &mut self.bounds[chunk + 1..] {
            *bound = bound.saturating_add_signed(delta);
        }
    }

    /// Whether a side can still be applied to the chunk: it changed it, and the result does not
    /// hold its lines yet.
    pub fn can_apply(&self, chunk: usize, side: Side) -> bool {
        if !self.changes(chunk, side) {
            return false;
        }
        // A side that deleted the lines has nothing to add below what the result holds.
        if self.is_conflict(chunk)
            && self.side_chunk(chunk, side).is_empty()
            && self.state(chunk) != State::Open
        {
            return false;
        }
        match self.state(chunk) {
            State::Open | State::Edited => true,
            State::Both => false,
            State::Local => side == Side::Incoming && self.is_conflict(chunk),
            State::Incoming => side == Side::Local && self.is_conflict(chunk),
        }
    }

    /// Whether the side's lines are what the result holds, so applying them again would only
    /// do it twice.
    pub fn is_applied(&self, chunk: usize, side: Side) -> bool {
        match self.state(chunk) {
            State::Local => side == Side::Local,
            State::Incoming => side == Side::Incoming,
            State::Both => self.changes(chunk, side),
            State::Open | State::Edited => false,
        }
    }

    /// Take a side's lines into the result. In a conflict that already took the other side, they
    /// go below it.
    pub fn apply(&mut self, chunk: usize, side: Side) -> bool {
        if !self.can_apply(chunk, side) {
            return false;
        }
        let taken = self.side_chunk(chunk, side).to_vec();
        let range = self.result_range(chunk);
        let append = self.is_conflict(chunk) && self.state(chunk) != State::Open;
        if append {
            self.splice(chunk, range.end..range.end, taken);
        } else {
            self.splice(chunk, range, taken);
        }
        true
    }

    /// Take a side's lines back out: the result goes back to the base, or to the other side.
    pub fn revert(&mut self, chunk: usize, side: Side) -> bool {
        let keep = match (self.state(chunk), side) {
            (State::Local, Side::Local) | (State::Incoming, Side::Incoming) => {
                self.base_chunk(chunk).to_vec()
            }
            (State::Both, Side::Local) => self.side_chunk(chunk, Side::Incoming).to_vec(),
            (State::Both, Side::Incoming) => self.side_chunk(chunk, Side::Local).to_vec(),
            _ => return false,
        };
        let range = self.result_range(chunk);
        self.splice(chunk, range, keep);
        true
    }

    /// The side whose lines "Apply non-conflicting changes" takes for the chunk, if it takes it.
    fn plain_side(&self, chunk: usize, which: Which) -> Option<Side> {
        let side = match self.chunks[chunk].kind {
            Kind::Local => Side::Local,
            Kind::Incoming => Side::Incoming,
            // Both sides made the same change: either way gives the same lines.
            Kind::Same => {
                if which == Which::Incoming {
                    Side::Incoming
                } else {
                    Side::Local
                }
            }
            Kind::Equal | Kind::Conflict => return None,
        };
        let wanted = match which {
            Which::All => true,
            Which::Local => side == Side::Local,
            Which::Incoming => side == Side::Incoming,
        };
        (wanted && self.state(chunk) == State::Open).then_some(side)
    }

    /// Apply every change that is not a conflict and not taken yet. Gives how many.
    pub fn apply_plain(&mut self, which: Which) -> usize {
        let mut count = 0;
        for chunk in 0..self.chunks.len() {
            if let Some(side) = self.plain_side(chunk, which)
                && self.apply(chunk, side)
            {
                count += 1;
            }
        }
        count
    }

    /// Changes that are not conflicts and not taken, which "Apply non-conflicting changes" would
    /// take.
    pub fn open_plain_count(&self, which: Which) -> usize {
        (0..self.chunks.len())
            .filter(|chunk| self.plain_side(*chunk, which).is_some())
            .count()
    }

    /// Make one side's file the result.
    pub fn accept(&mut self, side: Side) {
        self.result = match side {
            Side::Local => self.local.clone(),
            Side::Incoming => self.incoming.clone(),
        };
        let mut bounds: Vec<usize> = self
            .chunks
            .iter()
            .map(|chunk| match side {
                Side::Local => chunk.local.start,
                Side::Incoming => chunk.incoming.start,
            })
            .collect();
        bounds.push(self.result.len());
        self.bounds = bounds;
    }

    /// Cut the three texts again with another whitespace mode, keeping the result.
    pub fn set_mode(&mut self, mode: Whitespace) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        self.chunks = cut(&self.base, &self.local, &self.incoming, mode);
        // Where each base line went to in the result, to find the new chunks in it.
        let (a, b): (Vec<&str>, Vec<&str>) = (
            self.base.iter().map(String::as_str).collect(),
            self.result.iter().map(String::as_str).collect(),
        );
        let mut at = vec![0; self.base.len() + 1];
        let (mut i, mut j) = (0, 0);
        for op in proposal::operations(&a, &b) {
            match op {
                proposal::Op::Same(_) => {
                    at[i] = j;
                    i += 1;
                    j += 1;
                }
                proposal::Op::Removed(_) => {
                    at[i] = j;
                    i += 1;
                }
                proposal::Op::Added(_) => j += 1,
            }
        }
        at[self.base.len()] = self.result.len();
        let mut bounds: Vec<usize> = self.chunks.iter().map(|c| at[c.base.start]).collect();
        bounds.push(self.result.len());
        for index in 1..bounds.len() {
            bounds[index] = bounds[index].max(bounds[index - 1]);
        }
        self.bounds = bounds;
    }

    /// The text of the result box: the lines of each chunk, then a filler for every row of the
    /// chunk the result has no line for.
    pub fn display(&self, with_base: bool, filler: char) -> String {
        let mut shown: Vec<String> = Vec::new();
        for chunk in 0..self.chunks.len() {
            let own = self.result_chunk(chunk);
            shown.extend(own.iter().cloned());
            for _ in own.len()..self.height(chunk, with_base) {
                shown.push(filler.to_string());
            }
        }
        shown.join("\n")
    }

    /// The person typed in the result box: take its lines as the result and move the chunks'
    /// bounds along. `chunk` is where the caret was, which decides whose a new line is when it
    /// lands between two chunks.
    pub fn edit(&mut self, shown: &str, filler: char, caret_chunk: Option<usize>) {
        let new: Vec<String> = shown
            .split('\n')
            .filter(|line| *line != filler.to_string())
            .map(|line| line.replace(filler, ""))
            .collect();
        if new == self.result {
            return;
        }
        let regions = {
            let (a, b): (Vec<&str>, Vec<&str>) = (
                self.result.iter().map(String::as_str).collect(),
                new.iter().map(String::as_str).collect(),
            );
            let mut regions: Vec<(usize, usize, usize)> = Vec::new();
            let (mut i, mut j) = (0, 0);
            let mut open: Option<(usize, usize)> = None;
            for op in proposal::operations(&a, &b) {
                match op {
                    proposal::Op::Same(_) => {
                        if let Some((from, start)) = open.take() {
                            regions.push((from, i, j - start));
                        }
                        i += 1;
                        j += 1;
                    }
                    proposal::Op::Removed(_) => {
                        open.get_or_insert((i, j));
                        i += 1;
                    }
                    proposal::Op::Added(_) => {
                        open.get_or_insert((i, j));
                        j += 1;
                    }
                }
            }
            if let Some((from, start)) = open {
                regions.push((from, i, j - start));
            }
            regions
        };
        for (from, to, added) in regions.into_iter().rev() {
            self.move_bounds(from, to, added, caret_chunk);
        }
        self.result = new;
    }

    /// Lines `from..to` of the result were replaced by `added` lines.
    fn move_bounds(&mut self, from: usize, to: usize, added: usize, hint: Option<usize>) {
        let owner = if from == to {
            let mut candidates = (0..self.chunks.len())
                .filter(|chunk| self.bounds[*chunk] <= from && from <= self.bounds[*chunk + 1]);
            let all: Vec<usize> = candidates.by_ref().collect();
            hint.filter(|hint| all.contains(hint))
                .or_else(|| all.iter().copied().find(|chunk| self.bounds[*chunk] < from))
                .or_else(|| all.first().copied())
        } else {
            (0..self.chunks.len())
                .find(|chunk| self.bounds[*chunk] <= from && from < self.bounds[*chunk + 1])
        };
        let Some(owner) = owner else {
            return;
        };
        let delta = signed(added) - signed(to - from);
        for bound in &mut self.bounds[owner + 1..] {
            *bound = if *bound >= to {
                bound.saturating_add_signed(delta)
            } else {
                from + added
            };
        }
    }

    /// The chunk that owns a line of the result box, for the caret.
    pub fn chunk_of_row(&self, row: usize, with_base: bool) -> Option<usize> {
        let mut at = 0;
        (0..self.chunks.len()).find(|chunk| {
            at += self.height(*chunk, with_base);
            row < at
        })
    }

    /// The result file's text.
    pub fn text(&self) -> String {
        let mut text = self.result.join("\n");
        if self.final_newline && !self.result.is_empty() {
            text.push('\n');
        }
        text
    }
}

fn is_both(result: &[String], local: &[String], incoming: &[String]) -> bool {
    let joined = |first: &[String], second: &[String]| {
        result.len() == first.len() + second.len()
            && result[..first.len()] == *first
            && result[first.len()..] == *second
    };
    !local.is_empty()
        && !incoming.is_empty()
        && (joined(local, incoming) || joined(incoming, local))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    fn merge(local: &str, incoming: &str) -> Merge {
        Merge::new(BASE, local, incoming, Whitespace::Keep)
    }

    fn kinds(merge: &Merge) -> Vec<Kind> {
        merge.chunks().iter().map(|chunk| chunk.kind).collect()
    }

    #[test]
    fn the_same_lines_changed_on_both_sides_are_a_conflict() {
        let merge = merge("a\nB1\nc\nd\ne\nf\ng\n", "a\nB2\nc\nd\ne\nf\ng\n");
        assert_eq!(
            kinds(&merge),
            [Kind::Equal, Kind::Conflict, Kind::Equal],
            "{:?}",
            merge.chunks()
        );
        assert_eq!(merge.conflict_count(), 1);
        assert_eq!(merge.unresolved_count(), 1);
    }

    #[test]
    fn different_lines_do_not_conflict() {
        let merge = merge("a\nB\nc\nd\ne\nf\ng\n", "a\nb\nc\nd\ne\nF\ng\n");
        assert_eq!(merge.conflict_count(), 0);
        assert_eq!(merge.plain_change_count(), 2);
        assert_eq!(
            kinds(&merge),
            [
                Kind::Equal,
                Kind::Local,
                Kind::Equal,
                Kind::Incoming,
                Kind::Equal
            ]
        );
    }

    #[test]
    fn the_same_change_on_both_sides_is_not_a_conflict() {
        let merge = merge("a\nX\nc\nd\ne\nf\ng\n", "a\nX\nc\nd\ne\nf\ng\n");
        assert_eq!(kinds(&merge), [Kind::Equal, Kind::Same, Kind::Equal]);
    }

    #[test]
    fn plain_changes_apply_from_both_sides_from_the_left_or_from_the_right() {
        let local = "a\nB\nc\nd\ne\nf\ng\n";
        let incoming = "a\nb\nc\nd\ne\nF\ng\n";
        let mut all = merge(local, incoming);
        assert_eq!(all.apply_plain(Which::All), 2);
        assert_eq!(all.text(), "a\nB\nc\nd\ne\nF\ng\n");
        let mut left = merge(local, incoming);
        assert_eq!(left.apply_plain(Which::Local), 1);
        assert_eq!(left.text(), local);
        let mut right = merge(local, incoming);
        assert_eq!(right.apply_plain(Which::Incoming), 1);
        assert_eq!(right.text(), incoming);
        // Nothing is left to apply a second time.
        assert_eq!(all.apply_plain(Which::All), 0);
    }

    #[test]
    fn both_sides_of_a_conflict_go_one_below_the_other_in_either_order() {
        let (local, incoming) = ("a\nL\nc\nd\ne\nf\ng\n", "a\nR\nc\nd\ne\nf\ng\n");
        let mut left_first = merge(local, incoming);
        assert!(left_first.apply(1, Side::Local));
        assert_eq!(left_first.state(1), State::Local);
        assert_eq!(left_first.unresolved_count(), 0);
        assert!(!left_first.apply(1, Side::Local), "twice is a no-op");
        assert!(left_first.apply(1, Side::Incoming));
        assert_eq!(left_first.state(1), State::Both);
        assert_eq!(left_first.text(), "a\nL\nR\nc\nd\ne\nf\ng\n");
        let mut right_first = merge(local, incoming);
        assert!(right_first.apply(1, Side::Incoming));
        assert!(right_first.apply(1, Side::Local));
        assert_eq!(right_first.text(), "a\nR\nL\nc\nd\ne\nf\ng\n");
        // Taking a side back leaves the other.
        assert!(right_first.revert(1, Side::Incoming));
        assert_eq!(right_first.text(), "a\nL\nc\nd\ne\nf\ng\n");
        assert!(right_first.revert(1, Side::Local));
        assert_eq!(right_first.text(), BASE);
        assert_eq!(right_first.unresolved_count(), 1);
    }

    #[test]
    fn a_line_deleted_on_one_side_and_changed_on_the_other_is_a_conflict() {
        let mut merge = merge("a\nc\nd\ne\nf\ng\n", "a\nB\nc\nd\ne\nf\ng\n");
        assert_eq!(merge.conflict_count(), 1);
        assert!(merge.apply(1, Side::Local));
        assert_eq!(merge.text(), "a\nc\nd\ne\nf\ng\n");
    }

    #[test]
    fn a_side_that_deleted_the_lines_adds_nothing_below_the_other_side() {
        let mut merge = merge("a\nB\nc\nd\ne\nf\ng\n", "a\nc\nd\ne\nf\ng\n");
        assert!(merge.apply(1, Side::Local));
        assert!(!merge.can_apply(1, Side::Incoming));
        assert_eq!(merge.text(), "a\nB\nc\nd\ne\nf\ng\n");
        assert!(merge.is_applied(1, Side::Local));
    }

    #[test]
    fn added_by_both_with_different_content_is_one_conflict() {
        let mut merge = Merge::new("", "mine\n", "theirs\n", Whitespace::Keep);
        assert_eq!(merge.conflict_count(), 1);
        merge.apply(0, Side::Incoming);
        merge.apply(0, Side::Local);
        assert_eq!(merge.text(), "theirs\nmine\n");
    }

    #[test]
    fn accepting_a_side_takes_its_whole_file() {
        let mut merge = merge("a\nL\nc\nd\ne\nf\ng\nlocal end\n", "a\nR\nc\nd\ne\nf\ng\n");
        merge.accept(Side::Incoming);
        assert_eq!(merge.text(), "a\nR\nc\nd\ne\nf\ng\n");
        assert_eq!(merge.unresolved_count(), 0);
        merge.accept(Side::Local);
        assert_eq!(merge.text(), "a\nL\nc\nd\ne\nf\ng\nlocal end\n");
    }

    #[test]
    fn typing_in_the_result_keeps_the_chunks_in_place() {
        let mut merge = merge("a\nL\nc\nd\ne\nf\ng\n", "a\nR\nc\nd\ne\nf\ng\n");
        let filler = '\u{200b}';
        // A new line before the conflict and one inside it.
        let shown = merge.display(false, filler);
        assert_eq!(shown, "a\nb\nc\nd\ne\nf\ng");
        merge.edit("zero\na\nb\nc\nd\ne\nf\ng", filler, Some(0));
        assert_eq!(merge.result_chunk(1), ["b"]);
        merge.apply(1, Side::Incoming);
        assert_eq!(merge.text(), "zero\na\nR\nc\nd\ne\nf\ng\n");
        // Editing the taken lines makes the chunk edited, still resolved.
        let shown = merge.display(false, filler).replace('R', "my own");
        merge.edit(&shown, filler, Some(1));
        assert_eq!(merge.state(1), State::Edited);
        assert_eq!(merge.unresolved_count(), 0);
        assert_eq!(merge.text(), "zero\na\nmy own\nc\nd\ne\nf\ng\n");
    }

    #[test]
    fn a_line_typed_on_a_filler_row_joins_the_chunk_of_that_row() {
        // The incoming side adds two lines: the result has gaps opposite them.
        let mut merge = merge("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nx\ny\nc\nd\ne\nf\ng\n");
        let filler = '\u{200b}';
        let incoming = merge
            .chunks()
            .iter()
            .position(|chunk| chunk.kind == Kind::Incoming)
            .unwrap_or_default();
        assert_eq!(merge.height(incoming, false), 2);
        let shown = merge.display(false, filler);
        let typed = shown.replacen(filler, "typed", 1);
        merge.edit(&typed, filler, Some(incoming));
        assert_eq!(merge.result_chunk(incoming), ["typed"]);
        assert_eq!(merge.state(incoming), State::Edited);
    }

    #[test]
    fn whitespace_modes_hide_changes_that_are_only_whitespace() {
        let local = "a\n  b\nc\nd\ne\nf\ng\n";
        let incoming = "a\nb\nc\nd\ne\nF\ng\n";
        let mut merge = Merge::new(BASE, local, incoming, Whitespace::Keep);
        assert_eq!(merge.plain_change_count(), 2);
        merge.set_mode(Whitespace::All);
        assert_eq!(merge.plain_change_count(), 1);
        assert_eq!(merge.text(), BASE);
        merge.set_mode(Whitespace::Keep);
        assert_eq!(merge.plain_change_count(), 2);
    }

    #[test]
    fn rows_pad_the_shorter_columns() {
        let merge = merge("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nx\ny\nc\nd\ne\nf\ng\n");
        assert_eq!(merge.rows(false).len(), 9);
        assert_eq!(merge.first_rows(false)[0], 0);
        assert_eq!(merge.chunk_of_row(2, false), Some(1));
    }
}
