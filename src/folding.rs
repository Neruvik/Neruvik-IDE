//! Code folding: which blocks can fold, which are folded, and the text the editor shows
//! while some are.
//!
//! The editor's text widget never sees hidden text. It gets the *display text*: the real
//! text with the hidden characters of every folded block cut out. A fold hides the
//! characters `start..end` and comes in three kinds:
//!
//! - [`Kind::Closed`]: a block whose last line is a closing bracket matching the header's
//!   opening one (`fn a() {` … `}`). The hidden text runs from the end of the header up to
//!   the closing bracket, which then follows the header on one display line:
//!   `fn a() {}` with the `… N lines` badge painted between the brackets.
//! - [`Kind::Plain`]: any other block (indentation only, like Python). The hidden text runs
//!   from the end of the header line up to the end of the last body line, so the next line
//!   follows the header.
//! - [`Kind::Lines`]: whole lines without a header, such as the unchanged ones of a
//!   comparison. An empty line is left in their place, which holds only the badge.
//!
//! The badge is painted over a gap the layout leaves (`LayoutJob::append` with leading
//! space), not put in the text, so it never shifts an offset.
//!
//! All offsets are character offsets, like egui's cursors and `crate::carets`.
//!
//! One display offset, the *collapse point*, stands for every real offset from the fold's
//! `start` to its `end`. Which one it maps back to depends on what it is:
//! - a caret or an insertion goes to `start`, right after the header;
//! - the start of a removed range goes to `end`, and its end to `start`, so removing
//!   text next to the collapse point never takes the hidden text with it;
//! - only a range that spans the collapse point removes the hidden text too. The line that
//!   stands for whole lines is one of them, so a range from its start takes them as well.
//!
//! So real offsets inside a fold are not canonical: after one frame a caret there comes
//! back as `start`.

use crate::carets::Lines;
use std::hash::Hasher;
use std::ops::Range;

/// A tab counts as this many spaces when comparing indentation.
const TAB_WIDTH: usize = 4;

/// A block of lines that can fold: `header` stays visible, `header + 1 ..= last` hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub header: usize,
    pub last: usize,
    /// The line after the body when it closes the header's bracket at the same indentation.
    pub closer: Option<usize>,
}

/// Width of the leading whitespace of a line, `None` for a blank line.
fn indent_of(line: &str) -> Option<usize> {
    let mut width = 0;
    for character in line.chars() {
        match character {
            ' ' => width += 1,
            '\t' => width += TAB_WIDTH,
            other if other.is_whitespace() => {}
            _ => return Some(width),
        }
    }
    None
}

/// The bracket a header that ends in `opener` has to be closed with.
fn closing_for(opener: char) -> Option<char> {
    match opener {
        '{' => Some('}'),
        '(' => Some(')'),
        '[' => Some(']'),
        _ => None,
    }
}

/// The blocks a language server reports as folding ranges (`startLine` and `endLine`,
/// from 0). A range that ends on a line that closes the header's bracket keeps that line
/// as the block's `closer`, like an indentation block does; one that ends on a body line
/// is a plain block. Of several ranges from one header the longest wins.
pub fn from_ranges(text: &str, ranges: &[(usize, usize)]) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found: Vec<Block> = ranges
        .iter()
        .filter(|(start, end)| start < end && *end < lines.len())
        .map(|&(start, end)| {
            let closes = lines[start]
                .trim_end()
                .chars()
                .next_back()
                .and_then(closing_for)
                .is_some_and(|bracket| lines[end].trim_start().starts_with(bracket));
            if closes {
                Block {
                    header: start,
                    last: end - 1,
                    closer: Some(end),
                }
            } else {
                Block {
                    header: start,
                    last: end,
                    closer: None,
                }
            }
        })
        .collect();
    // The reported end: the closer of a closed block, the last line of a plain one.
    found.sort_by_key(|block| {
        (
            block.header,
            std::cmp::Reverse(block.closer.unwrap_or(block.last)),
        )
    });
    found.dedup_by_key(|block| block.header);
    found
}

/// The blocks of `text` that fold by indentation, ordered by header line.
///
/// A line opens a block when the lines after it are indented deeper. The block ends at the
/// last non-blank line before the indentation comes back. When the line that ends it is
/// the matching closing bracket, it is the block's `closer`.
pub fn blocks(text: &str) -> Vec<Block> {
    struct Open {
        indent: usize,
        header: usize,
        closing: Option<char>,
    }
    let mut found = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut close =
        |open: &mut Vec<Open>, previous: Option<usize>, ending: Option<(usize, usize, &str)>| {
            while let Some(top) = open.last() {
                if ending.is_some_and(|(_, indent, _)| top.indent < indent) {
                    break;
                }
                let Some(top) = open.pop() else { break };
                let Some(last) = previous.filter(|last| *last > top.header) else {
                    continue;
                };
                let closer = ending
                    .filter(|(_, indent, content)| {
                        *indent == top.indent
                            && top.closing.is_some()
                            && content.trim_start().chars().next() == top.closing
                    })
                    .map(|(line, _, _)| line);
                found.push(Block {
                    header: top.header,
                    last,
                    closer,
                });
            }
        };
    for (line, content) in text.split('\n').enumerate() {
        let Some(indent) = indent_of(content) else {
            continue;
        };
        close(&mut open, previous, Some((line, indent, content)));
        open.push(Open {
            indent,
            header: line,
            closing: content.trim_end().chars().last().and_then(closing_for),
        });
        previous = Some(line);
    }
    close(&mut open, previous, None);
    found.sort_by_key(|block| block.header);
    found
}

/// The shapes a fold can have, see the module documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Closed,
    Plain,
    Lines,
}

/// A folded block: the hidden characters `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fold {
    start: usize,
    end: usize,
    kind: Kind,
    /// Of the hidden text, to notice an edit that moved it.
    hash: u64,
    /// The closing bracket at `end` of a closed fold, to notice an edit that replaced it.
    closer: Option<char>,
}

impl Fold {
    /// The fold hiding `start..end` of the text with these characters.
    fn new(chars: &[char], start: usize, end: usize, kind: Kind) -> Self {
        Self {
            start,
            end,
            kind,
            hash: hash_chars(chars[start..end].iter().copied()),
            closer: match kind {
                Kind::Closed => chars.get(end).copied(),
                Kind::Plain | Kind::Lines => None,
            },
        }
    }

    /// Whether a caret at the real offset would sit inside the hidden text. The `end` of a
    /// plain fold is the end of its last hidden line, the `end` of a closed one is the
    /// start of the closing bracket, which stays visible. Whole lines hide with both ends.
    fn conceals(&self, real: usize) -> bool {
        if self.kind == Kind::Lines {
            return (self.start..=self.end).contains(&real);
        }
        self.start < real && (real < self.end || (real == self.end && self.kind == Kind::Plain))
    }

    /// Whether the text still has this fold's hidden text in its shape.
    fn holds(&self, chars: &[char]) -> bool {
        well_formed(chars, self.start, self.end, self.kind)
            && self.closed_at(chars, self.end)
            && hash_chars(chars[self.start..self.end].iter().copied()) == self.hash
    }

    /// Whether the fold's closing bracket, if it has one, is at `end`.
    fn closed_at(&self, chars: &[char], end: usize) -> bool {
        self.closer
            .is_none_or(|closer| chars.get(end) == Some(&closer))
    }

    /// Whether this fold and the characters `start..end` share some but neither holds the
    /// other.
    fn crosses(&self, start: usize, end: usize) -> bool {
        self.start < end
            && start < self.end
            && !(self.start <= start && end <= self.end)
            && !(start <= self.start && self.end <= end)
    }

    /// The fold after the real text changed from `start..end` to `inserted` characters;
    /// `None` when the edit touches it.
    fn after_edit(self, start: usize, end: usize, inserted: usize) -> Option<Self> {
        if end <= self.start {
            let shift = |at: usize| at - (end - start) + inserted;
            Some(Self {
                start: shift(self.start),
                end: shift(self.end),
                ..self
            })
        } else {
            (self.end <= start).then_some(self)
        }
    }
}

fn hash_chars(chars: impl Iterator<Item = char>) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    for character in chars {
        hasher.write_u32(u32::from(character));
    }
    hasher.finish()
}

/// Whether `start..end` of the text is a fold's shape: it starts at the line break that
/// ends the header, and ends at a line break (or the end of the text) for a plain fold or
/// at the first character after the indentation of a line for a closed one.
fn well_formed(chars: &[char], start: usize, end: usize, kind: Kind) -> bool {
    if start >= end || end > chars.len() {
        return false;
    }
    if kind == Kind::Lines {
        let starts = start == 0 || chars[start - 1] == '\n';
        return starts && (end == chars.len() || breaks_line(chars, end));
    }
    if !breaks_line(chars, start) {
        return false;
    }
    match kind {
        Kind::Plain | Kind::Lines => end == chars.len() || breaks_line(chars, end),
        Kind::Closed => {
            end < chars.len()
                && !chars[end].is_whitespace()
                && chars[..end]
                    .iter()
                    .rev()
                    .take_while(|character| **character != '\n')
                    .all(|character| character.is_whitespace())
        }
    }
}

/// Whether a line ending, `\n` or `\r\n`, starts at `at`.
fn breaks_line(chars: &[char], at: usize) -> bool {
    match chars.get(at) {
        Some('\n') => true,
        Some('\r') => chars.get(at + 1) == Some(&'\n'),
        _ => false,
    }
}

/// Where the line ending of `line` starts: before its `\r` when it ends in `\r\n`, so
/// that a fold's collapse point is before the whole ending.
fn ending_of(chars: &[char], lines: &Lines, line: usize) -> usize {
    let end = lines.end(line);
    if end > lines.start(line) && chars.get(end - 1) == Some(&'\r') {
        end - 1
    } else {
        end
    }
}

/// Whether a fold starting at `start` hangs off the end of `line`, after `\n` or before
/// `\r\n`.
fn starts_at_end_of(lines: &Lines, line: usize, start: usize) -> bool {
    let end = lines.end(line);
    start == end || (start + 1 == end && end > lines.start(line))
}

/// The first and one past the last character that differ between two texts, in each.
fn changed_chars(old: &str, new: &str) -> (usize, usize, usize) {
    let (old_len, new_len) = (old.chars().count(), new.chars().count());
    let prefix = common_prefix(old, new);
    let suffix = common_suffix(old, new, old_len.min(new_len) - prefix);
    (prefix, old_len - suffix, new_len - suffix)
}

fn common_prefix(old: &str, new: &str) -> usize {
    old.chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count()
}

fn common_suffix(old: &str, new: &str, limit: usize) -> usize {
    old.chars()
        .rev()
        .zip(new.chars().rev())
        .take(limit)
        .take_while(|(a, b)| a == b)
        .count()
}

/// The two ways to see a change as one replaced span: as far right as possible (longest
/// common prefix first) and as far left (longest common suffix first). They differ when
/// the inserted or removed text repeats a neighboring character, such as a line break
/// typed in front of a line break, and a fold may be only on one side of that.
fn changed_windows(old: &str, new: &str) -> [(usize, usize, usize); 2] {
    let (old_len, new_len) = (old.chars().count(), new.chars().count());
    let right = changed_chars(old, new);
    let suffix = common_suffix(old, new, old_len.min(new_len));
    let prefix = common_prefix(old, new).min(old_len.min(new_len) - suffix);
    [right, (prefix, old_len - suffix, new_len - suffix)]
}

/// The folded blocks of one document, ordered and never overlapping.
#[derive(Clone, Debug, Default)]
pub struct Folds {
    list: Vec<Fold>,
    /// Changes whenever the display text may have changed, for caches.
    generation: u64,
}

impl Folds {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn touch(&mut self) {
        self.generation += 1;
    }

    /// The first and the last line of every fold; the first is the header, if it has one.
    pub fn spans(&self, lines: &Lines) -> Vec<(usize, usize)> {
        self.list
            .iter()
            .map(|fold| (lines.line(fold.start), lines.line(fold.end)))
            .collect()
    }

    /// Whether the block under `header` is folded.
    pub fn is_folded(&self, lines: &Lines, header: usize) -> bool {
        header < lines.count()
            && self
                .list
                .iter()
                .any(|fold| starts_at_end_of(lines, header, fold.start))
    }

    /// Folds a block. False when it cannot: the block already hides inside a fold, crosses
    /// one, or has no body.
    pub fn fold(&mut self, text: &str, lines: &Lines, block: Block) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let Some(fold) = shape(&chars, lines, block) else {
            return false;
        };
        if self.list.iter().any(|old| {
            (old.start <= fold.start && fold.end <= old.end) || old.crosses(fold.start, fold.end)
        }) {
            return false;
        }
        self.list
            .retain(|old| !(fold.start <= old.start && old.end <= fold.end));
        let at = self.list.partition_point(|old| old.start < fold.start);
        self.list.insert(at, fold);
        self.touch();
        true
    }

    /// Folds or unfolds the block under `header`; true when something changed.
    pub fn toggle(&mut self, text: &str, lines: &Lines, found: &[Block], header: usize) -> bool {
        if self.is_folded(lines, header) {
            self.list
                .retain(|fold| !starts_at_end_of(lines, header, fold.start));
            self.touch();
            return true;
        }
        found
            .binary_search_by_key(&header, |block| block.header)
            .is_ok_and(|at| self.fold(text, lines, found[at]))
    }

    /// Folds every outermost block. One pass: the text's characters are read once, and
    /// each new fold hashes only its own text.
    pub fn fold_all(&mut self, text: &str, lines: &Lines, found: &[Block]) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let mut added: Vec<Fold> = Vec::new();
        let mut covered: Option<usize> = None;
        for block in found {
            if covered.is_some_and(|last| block.header <= last) {
                continue;
            }
            let Some((start, end, kind)) = bounds(&chars, lines, *block) else {
                continue;
            };
            // The old folds are ordered and apart: only the last one starting at or before
            // the new fold can hold it, and only those up to its end can cross it.
            let from = self.list.partition_point(|old| old.start <= start);
            if let Some(old) = from.checked_sub(1).map(|at| self.list[at])
                && end <= old.end
            {
                // Every block with its header before the old fold's last line starts
                // inside it too: skip them all, nothing of them is read.
                covered = lines.line(old.end).checked_sub(1);
                continue;
            }
            let until = self.list.partition_point(|old| old.start < end);
            if self.list[from.saturating_sub(1)..until]
                .iter()
                .any(|old| old.crosses(start, end))
            {
                continue;
            }
            covered = Some(block.last);
            added.push(Fold::new(&chars, start, end, kind));
        }
        if added.is_empty() {
            return false;
        }
        // The new folds are ordered and apart too; an old fold inside one of them goes.
        let mut list: Vec<Fold> = self
            .list
            .iter()
            .filter(|old| {
                let at = added.partition_point(|new| new.start <= old.start);
                at.checked_sub(1).is_none_or(|at| old.end > added[at].end)
            })
            .copied()
            .collect();
        list.extend(added);
        list.sort_by_key(|fold| fold.start);
        self.list = list;
        self.touch();
        true
    }

    /// Folds exactly these runs of whole lines, each from its first to its last line. They
    /// are ordered and apart.
    pub fn fold_lines(&mut self, text: &str, lines: &Lines, runs: &[(usize, usize)]) {
        let chars: Vec<char> = text.chars().collect();
        self.list = runs
            .iter()
            .filter(|(first, last)| first <= last && *last < lines.count())
            .map(|&(first, last)| (lines.start(first), ending_of(&chars, lines, last)))
            .filter(|(start, end)| start < end)
            .map(|(start, end)| Fold::new(&chars, start, end, Kind::Lines))
            .collect();
        self.touch();
    }

    pub fn unfold_all(&mut self) -> bool {
        let changed = !self.list.is_empty();
        self.list.clear();
        if changed {
            self.touch();
        }
        changed
    }

    /// Unfolds the fold that hides the real offset `at`; true when there was one.
    pub fn unfold_at(&mut self, at: usize) -> bool {
        let before = self.list.len();
        self.list.retain(|fold| !fold.conceals(at));
        let changed = self.list.len() != before;
        if changed {
            self.touch();
        }
        changed
    }

    /// Unfolds the fold at index `index` of the projection's cuts.
    pub fn unfold_index(&mut self, index: usize) -> bool {
        if index >= self.list.len() {
            return false;
        }
        self.list.remove(index);
        self.touch();
        true
    }

    /// Keeps the folds in place after the real text changed from `start..end` to
    /// `inserted` characters. Folds before the edit stay, folds after it move, and one the
    /// edit touches is dropped, which unfolds it.
    pub fn apply_edit(&mut self, start: usize, end: usize, inserted: usize) {
        self.list = self
            .list
            .iter()
            .filter_map(|fold| fold.after_edit(start, end, inserted))
            .collect();
        self.touch();
    }

    /// Drops the folds whose text no longer has a fold's shape or is no longer the text
    /// that was folded, for example when an edit replaced a closing bracket. Call it
    /// after `apply_edit`.
    pub fn validate(&mut self, text: &str) {
        let chars: Vec<char> = text.chars().collect();
        let before = self.list.len();
        self.list.retain(|fold| fold.holds(&chars));
        if self.list.len() != before {
            self.touch();
        }
    }

    /// Follows any change of the real text, such as formatting, an agent's edit, several
    /// carets typing or undo. The changed part found by comparing the texts can span
    /// untouched folds, so a fold that does not survive it is looked up again: the one
    /// place its header line and hidden text occur in the new text.
    pub fn follow(&mut self, old: &str, new: &str) {
        if self.list.is_empty() || old == new {
            return;
        }
        let windows = changed_windows(old, new);
        let chars: Vec<char> = new.chars().collect();
        let chars = chars.as_slice();
        let mut kept = Vec::with_capacity(self.list.len());
        let mut lost = Vec::new();
        for fold in &self.list {
            let moved = windows.iter().find_map(|&(start, old_end, new_end)| {
                fold.after_edit(start, old_end, new_end - start)
                    .filter(|moved| moved.holds(chars))
            });
            match moved {
                Some(moved) => kept.push(moved),
                None => lost.push(*fold),
            }
        }
        if !lost.is_empty() {
            let texts = Texts::new(old, new, chars);
            for fold in lost {
                if let Some(found) = texts.find_again(fold) {
                    kept.push(found);
                }
            }
        }
        kept.sort_by_key(|fold| fold.start);
        // Relocated folds can land on each other; keep the earlier one.
        let mut last_end = 0;
        kept.retain(|fold| {
            let apart = fold.start >= last_end;
            if apart {
                last_end = fold.end;
            }
            apart
        });
        self.list = kept;
        self.touch();
    }
}

/// The fold a block would be in the text with these characters: `None` when it has no
/// body.
fn shape(chars: &[char], lines: &Lines, block: Block) -> Option<Fold> {
    let (start, end, kind) = bounds(chars, lines, block)?;
    Some(Fold::new(chars, start, end, kind))
}

/// Where a block's fold would start and end, and its kind, without reading its text.
fn bounds(chars: &[char], lines: &Lines, block: Block) -> Option<(usize, usize, Kind)> {
    if block.last <= block.header || block.last >= lines.count() {
        return None;
    }
    let start = ending_of(chars, lines, block.header);
    let (end, kind) = match block.closer.filter(|closer| *closer < lines.count()) {
        Some(closer) => {
            let line = lines.start(closer);
            let indent = chars[line.min(chars.len())..]
                .iter()
                .take_while(|character| character.is_whitespace() && **character != '\n')
                .count();
            (line + indent, Kind::Closed)
        }
        None => (ending_of(chars, lines, block.last), Kind::Plain),
    };
    (start < end && end <= chars.len()).then_some((start, end, kind))
}

/// The old and new text of a change, indexed once for looking folds up again.
struct Texts<'a> {
    old_chars: Vec<char>,
    old_lines: Lines,
    new: &'a str,
    chars: &'a [char],
    /// The byte offset of each character of the new text.
    new_bytes: Vec<usize>,
}

impl<'a> Texts<'a> {
    fn new(old: &'a str, new: &'a str, chars: &'a [char]) -> Self {
        Self {
            old_chars: old.chars().collect(),
            old_lines: Lines::new(old),
            new,
            chars,
            new_bytes: new.char_indices().map(|(byte, _)| byte).collect(),
        }
    }

    /// Where `fold` is in the new text: its header line and hidden text have to occur
    /// exactly once, and there as the shape a fold needs. The hidden text alone does not
    /// tell which block it was (another block can have or get the same body in the same
    /// change), so a fold whose header line changed is dropped: it opens, and nothing is
    /// lost.
    fn find_again(&self, fold: Fold) -> Option<Fold> {
        let line = self.old_lines.start(self.old_lines.line(fold.start));
        self.find_unique(fold, line)
    }

    /// The fold at the one place the old text from `from` to the fold's end occurs in the
    /// new text.
    fn find_unique(&self, fold: Fold, from: usize) -> Option<Fold> {
        let end = fold.end.min(self.old_chars.len());
        let needle: String = self.old_chars[from.min(end)..end].iter().collect();
        let once = |text: &str| {
            let mut found = text.match_indices(&needle);
            let first = found.next()?.0;
            found.next().is_none().then_some(first)
        };
        let byte = once(self.new)?;
        let begin = self.new_bytes.partition_point(|at| *at < byte);
        let (start, end) = (begin + fold.start - from, begin + fold.end - from);
        (well_formed(self.chars, start, end, fold.kind) && fold.closed_at(self.chars, end))
            .then_some(Fold { start, end, ..fold })
    }
}

/// A change of the real text: the characters `start..end` become `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Edit {
    pub fn apply(&self, text: &mut String) {
        let (start, end) = (byte_index(text, self.start), byte_index(text, self.end));
        text.replace_range(start..end, &self.text);
    }
}

/// A change of the display text, as the text edit made it: the characters `start..end`
/// become `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// The text with these edits made: ordered, apart, and in the text's own offsets.
pub fn apply_all(text: &str, edits: &[Edit]) -> String {
    let mut chars = text.chars();
    let mut output = String::with_capacity(text.len());
    let mut position = 0;
    for edit in edits {
        output.extend(chars.by_ref().take(edit.start.saturating_sub(position)));
        chars
            .by_ref()
            .take(edit.end.saturating_sub(edit.start))
            .for_each(drop);
        output.push_str(&edit.text);
        position = edit.end.max(position);
    }
    output.extend(chars);
    output
}

fn byte_index(text: &str, characters: usize) -> usize {
    text.char_indices()
        .nth(characters)
        .map_or(text.len(), |(byte, _)| byte)
}

/// What an edit of the display text means for the real text.
#[derive(Debug, PartialEq, Eq)]
pub enum Reconcile {
    Same,
    Edit(Edit),
    /// The edit removes text that starts at a plain fold's collapse point, the line break
    /// after the hidden lines. It would glue the last hidden line to the next one, so
    /// unfold the fold (by its index) and drop the edit instead of guessing.
    Unfold(usize),
}

/// A place in the display text where a fold's hidden text was cut out.
#[derive(Clone, Debug)]
struct Cut {
    /// Display offset of the collapse point.
    at: usize,
    hidden: Range<usize>,
    kind: Kind,
    /// How many lines the fold hides.
    lines: usize,
    /// The display line of the collapse point, which is the header's.
    line: usize,
}

#[cfg(test)]
impl Cut {
    fn conceals(&self, real: usize) -> bool {
        if self.kind == Kind::Lines {
            return (self.hidden.start..=self.hidden.end).contains(&real);
        }
        self.hidden.start < real
            && (real < self.hidden.end || (real == self.hidden.end && self.kind == Kind::Plain))
    }
}

/// A fold's marker in the display: where to paint `… N lines`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge {
    /// Display line of the header.
    pub line: usize,
    /// Display offset the badge sits at: the end of the header text. For a closed fold the
    /// layout leaves a gap there, before the closing bracket.
    pub at: usize,
    pub hidden: usize,
    pub kind: Kind,
    pub fold: usize,
}

/// The display text and the mapping between it and the real text.
#[derive(Clone, Debug, Default)]
pub struct Projection {
    display: String,
    cuts: Vec<Cut>,
    /// The real line of each display line.
    visible: Vec<usize>,
}

impl Projection {
    pub fn new(text: &str, folds: &Folds) -> Self {
        let lines = Lines::new(text);
        let mut display = String::with_capacity(text.len());
        let mut cuts = Vec::with_capacity(folds.list.len());
        let mut chars = text.chars();
        let (mut position, mut removed, mut line) = (0, 0, 0);
        for fold in &folds.list {
            display.extend(
                chars
                    .by_ref()
                    .take(fold.start.saturating_sub(position))
                    .inspect(|character| line += usize::from(*character == '\n')),
            );
            let hidden = fold.end - fold.start;
            let breaks = chars
                .by_ref()
                .take(hidden)
                .filter(|character| *character == '\n')
                .count();
            cuts.push(Cut {
                at: fold.start - removed,
                hidden: fold.start..fold.end,
                kind: fold.kind,
                lines: match fold.kind {
                    Kind::Closed => breaks.saturating_sub(1),
                    Kind::Plain => breaks,
                    Kind::Lines => breaks + 1,
                },
                line,
            });
            removed += hidden;
            position = fold.end;
        }
        display.extend(chars);
        // A line is hidden when it starts inside a fold: after the header's line break,
        // up to and including the start of the closing bracket's text.
        let mut visible = Vec::with_capacity(lines.count());
        let mut next = 0;
        for line in 0..lines.count() {
            let start = lines.start(line);
            while cuts.get(next).is_some_and(|cut| cut.hidden.end < start) {
                next += 1;
            }
            if cuts.get(next).is_none_or(|cut| cut.hidden.start >= start) {
                visible.push(line);
            }
        }
        Self {
            display,
            cuts,
            visible,
        }
    }

    /// The text the editor widget shows and edits.
    pub fn text(&self) -> &str {
        &self.display
    }

    /// The display offset of a real one; offsets inside a fold land on its collapse point.
    pub fn to_display(&self, real: usize) -> usize {
        let mut removed = 0;
        for cut in &self.cuts {
            if real < cut.hidden.start {
                break;
            }
            if real <= cut.hidden.end {
                return cut.at;
            }
            removed += cut.hidden.len();
        }
        real - removed
    }

    /// The real offset of a display one, for a caret or an insertion: the collapse point
    /// is the start of its fold, right after the header.
    pub fn to_real(&self, display: usize) -> usize {
        display + self.hidden_before(|at| at < display)
    }

    fn hidden_before(&self, before: impl Fn(usize) -> bool) -> usize {
        self.cuts
            .iter()
            .take_while(|cut| before(cut.at))
            .map(|cut| cut.hidden.len())
            .sum()
    }

    /// The real characters of a removed display range. It takes the hidden text only
    /// when it spans the collapse point: a range that starts there begins after the hidden
    /// text, one that ends there stops before it.
    pub fn range_to_real(&self, start: usize, end: usize) -> Range<usize> {
        if start == end {
            let at = self.to_real(start);
            return at..at;
        }
        let whole = self
            .cuts
            .iter()
            .find(|cut| cut.at == start && cut.kind == Kind::Lines);
        let from = match whole {
            Some(cut) => cut.hidden.start,
            None => start + self.hidden_before(|at| at <= start),
        };
        from..self.to_real(end)
    }

    /// A display selection as `(anchor, head)` of the real text. A non-empty one is a
    /// range, as in `range_to_real`: it takes the hidden text only when it spans a collapse
    /// point, so a selection of the closing bracket alone stays the bracket.
    pub fn selection_to_real(&self, anchor: usize, head: usize) -> (usize, usize) {
        let real = self.range_to_real(anchor.min(head), anchor.max(head));
        if anchor <= head {
            (real.start, real.end)
        } else {
            (real.end, real.start)
        }
    }

    /// The index of the fold that hides the real offset, if any.
    #[cfg(test)]
    pub fn hidden_at(&self, real: usize) -> Option<usize> {
        self.cuts.iter().position(|cut| cut.conceals(real))
    }

    pub fn line_count(&self) -> usize {
        self.visible.len()
    }

    /// Whether a display line only stands for whole lines that are folded.
    pub fn stands_for_lines(&self, display: usize) -> bool {
        self.cuts
            .binary_search_by_key(&display, |cut| cut.line)
            .is_ok_and(|at| self.cuts[at].kind == Kind::Lines)
    }

    /// The real line shown on a display line.
    pub fn real_line(&self, display: usize) -> usize {
        self.visible
            .get(display)
            .or(self.visible.last())
            .copied()
            .unwrap_or(0)
    }

    /// The display line of a real one; a hidden line gives its fold's header.
    pub fn display_line(&self, real: usize) -> usize {
        self.visible
            .partition_point(|line| *line <= real)
            .saturating_sub(1)
    }

    /// The real lines on display, for coloring and numbering.
    pub fn visible_lines(&self) -> &[usize] {
        &self.visible
    }

    /// The folds to mark, in order.
    pub fn badges(&self) -> Vec<Badge> {
        self.cuts
            .iter()
            .enumerate()
            .map(|(fold, cut)| Badge {
                line: cut.line,
                at: cut.at,
                hidden: cut.lines,
                kind: cut.kind,
                fold,
            })
            .collect()
    }

    /// What the widget's edit means for the real text: the display text `after` replaced
    /// this projection's text. Seen as one change, from the first character that differs to
    /// the last; the text edit's own changes, when known, go to `replace` one by one.
    #[cfg(test)]
    pub fn reconcile(&self, after: &str) -> Reconcile {
        match self.change_to(after) {
            Some(change) => self.replace(&change),
            None => Reconcile::Same,
        }
    }

    /// The display text `after` as one change of this projection's text; `None` when it is
    /// the same text.
    pub fn change_to(&self, after: &str) -> Option<Change> {
        if after == self.display {
            return None;
        }
        let (start, old_end, new_end) = changed_chars(&self.display, after);
        Some(Change {
            start,
            end: old_end,
            text: after.chars().skip(start).take(new_end - start).collect(),
        })
    }

    /// What one change of the display text means for the real text.
    pub fn replace(&self, change: &Change) -> Reconcile {
        let Change { start, end, text } = change;
        if start == end && text.is_empty() {
            return Reconcile::Same;
        }
        // Removing the line break that follows a plain fold's hidden lines.
        if end > start
            && let Some(fold) = self
                .cuts
                .iter()
                .position(|cut| cut.kind == Kind::Plain && cut.at == *start)
        {
            return Reconcile::Unfold(fold);
        }
        // Removing only the line break of the line that stands for whole lines.
        if *end == *start + 1
            && let Some(fold) = self
                .cuts
                .iter()
                .position(|cut| cut.kind == Kind::Lines && cut.at == *start)
        {
            return Reconcile::Unfold(fold);
        }
        let real = self.range_to_real(*start, *end);
        Reconcile::Edit(Edit {
            start: real.start,
            end: real.end,
            text: text.clone(),
        })
    }
}

/// The line of the display text that holds the character offset.
#[cfg(test)]
fn display_line_of(display: &str, at: usize) -> usize {
    display.chars().take(at).filter(|c| *c == '\n').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_lines_leave_an_empty_line_that_stands_for_them() {
        let text = "a\nb {\n  c\n}\nd";
        let mut folds = Folds::default();
        folds.fold_lines(text, &Lines::new(text), &[(1, 3)]);
        let view = Projection::new(text, &folds);
        assert_eq!(view.text(), "a\n\nd");
        assert_eq!((view.badges()[0].line, view.badges()[0].hidden), (1, 3));
        assert_eq!(view.visible_lines(), [0, 1, 4]);
        assert!(view.stands_for_lines(1) && !view.stands_for_lines(0));
        assert_eq!(folds.spans(&Lines::new(text)), [(1, 3)]);
        // A selection from the start of the empty line, or over it, takes the lines.
        assert_eq!(view.selection_to_real(2, 4), (2, 13));
        assert_eq!(view.selection_to_real(0, 4), (0, 13));
        assert_eq!(view.selection_to_real(0, 2), (0, 2));
        // Delete there would pull the next line into the hidden ones.
        let delete = Change {
            start: 2,
            end: 3,
            text: String::new(),
        };
        assert_eq!(view.replace(&delete), Reconcile::Unfold(0));
        // Going to any of the lines opens them, the first one too.
        assert!(folds.clone().unfold_at(2));
        // What is typed there goes before the lines, which are no longer whole then.
        folds.follow(text, "a\nXb {\n  c\n}\nd");
        assert!(folds.is_empty());
    }

    #[test]
    fn whole_lines_stay_folded_while_other_lines_change() {
        let text = "a\nb\nc\nd";
        let mut folds = Folds::default();
        folds.fold_lines(text, &Lines::new(text), &[(1, 2)]);
        folds.follow(text, "new\na\nb\nc\nd");
        let lines = Lines::new("new\na\nb\nc\nd");
        assert_eq!(folds.spans(&lines), [(2, 3)]);
        folds.follow("new\na\nb\nc\nd", "new\na\nb\nX\nd");
        assert!(folds.is_empty());
    }

    #[test]
    fn rust_analyzers_folding_ranges_become_blocks() {
        // A Windows checkout may turn the fixture's line breaks into CRLF.
        let text = include_str!("../tests/fixtures/folding/main.rs").replace("\r\n", "\n");
        let text = text.as_str();
        let ranges: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/folding/rust-analyzer.json"))
                .expect("a list of ranges");
        let ranges: Vec<(usize, usize)> = ranges
            .iter()
            .map(|range| {
                let line = |key: &str| usize::try_from(range[key].as_u64().expect("a line"));
                (
                    line("startLine").expect("fits"),
                    line("endLine").expect("fits"),
                )
            })
            .collect();
        let found = from_ranges(text, &ranges);
        let summary: Vec<(usize, usize, Option<usize>)> = found
            .iter()
            .map(|block| (block.header, block.last, block.closer))
            .collect();
        assert_eq!(
            summary,
            [
                (2, 4, Some(5)),
                (7, 15, Some(16)),
                (8, 14, Some(15)),
                // `if … else`: the longest range, closed by the last `}`.
                (10, 13, Some(14)),
                (12, 13, Some(14)),
                (18, 23, Some(24)),
                (19, 21, Some(22)),
            ]
        );
        // Folding the `if` keeps the closing bracket on its line.
        let mut folds = Folds::default();
        let lines = Lines::new(text);
        assert!(folds.fold(text, &lines, found[3]));
        let shown = Projection::new(text, &folds);
        assert!(shown.text().contains("        if t > 0 {}\n"));
    }

    const SAMPLE: &str = "\
use std::fmt;

fn one() {
    let a = 1;

    if a > 0 {
        println!(\"{a}\");
    }
}

fn two() {
    let b = 2;
}
";

    const BRANCHES: &str = "if x {\n    a();\n} else {\n    b();\n}\nafter();\n";

    const PYTHON: &str = "def f():\n\tx = 1\n\n\tif x:\n\t\treturn x\n";

    #[test]
    fn a_selection_of_the_closing_bracket_alone_is_the_bracket() {
        let folds = folded(SAMPLE, &[10]);
        let view = Projection::new(SAMPLE, &folds);
        let close = SAMPLE.rfind('}').expect("closer");
        let at = view.to_display(close);
        assert_eq!(view.text().chars().nth(at), Some('}'));
        assert_eq!(view.selection_to_real(at, at + 1), (close, close + 1));
        assert_eq!(view.selection_to_real(at + 1, at), (close + 1, close));
        // The bracket with the header: the hidden text is between them, so it comes along.
        let open = SAMPLE.rfind('{').expect("opener");
        assert_eq!(view.selection_to_real(at - 1, at + 1), (open, close + 1));
        assert_eq!(
            view.selection_to_real(at, at),
            (view.to_real(at), view.to_real(at))
        );
    }

    /// Review of #48: a block that crosses a fold (from the language server's blocks on
    /// one side and the indentation's on the other) is refused instead of producing
    /// overlapping cuts.
    #[test]
    fn a_block_that_crosses_a_fold_is_refused() {
        let text = "a\n  b\n  c\n  d\ne\n";
        let lines = Lines::new(text);
        let plain = |header, last| Block {
            header,
            last,
            closer: None,
        };
        let mut folds = Folds::default();
        assert!(folds.fold(text, &lines, plain(0, 2)));
        assert!(
            !folds.fold(text, &lines, plain(1, 3)),
            "starts inside, ends after"
        );
        let mut folds = Folds::default();
        assert!(folds.fold(text, &lines, plain(1, 3)));
        assert!(
            !folds.fold(text, &lines, plain(0, 2)),
            "starts before, ends inside"
        );
        assert_eq!(folds.list.len(), 1);
        assert!(!folds.fold_all(text, &lines, &[plain(0, 2)]));
        assert_eq!(Projection::new(text, &folds).text(), "a\n  b\ne\n");
        // Containing the fold is still fine: the outer fold takes the inner one in.
        assert!(folds.fold(text, &lines, plain(0, 3)));
        assert_eq!(folds.list.len(), 1);
    }

    /// Review of #48: replacing only the closing bracket keeps the hidden text untouched,
    /// but the fold no longer has its closer, so it opens.
    #[test]
    fn replacing_the_closing_bracket_drops_the_fold() {
        let text = "fn f() {\n    body();\n}\n";
        let mut folds = folded(text, &[0]);
        let close = text.find('}').expect("closer");
        let mut edited = text.to_owned();
        edited.replace_range(close..=close, "]");
        folds.apply_edit(close, close + 1, 1);
        folds.validate(&edited);
        assert!(folds.is_empty(), "{:?}", folds.list);
        // Text typed after the closer keeps the fold.
        let mut folds = folded(text, &[0]);
        let mut edited = text.to_owned();
        edited.insert(close + 1, ';');
        folds.apply_edit(close + 1, close + 1, 1);
        folds.validate(&edited);
        assert_eq!(folds.list.len(), 1);
    }

    /// Review of #48: of two ranges from one header the longest wins, whichever comes
    /// first, so `}` goes on the header line.
    #[test]
    fn the_longest_reported_range_of_a_header_wins_in_any_order() {
        let text = "fn f() {\n    body();\n}\n";
        for ranges in [[(0, 1), (0, 2)], [(0, 2), (0, 1)]] {
            assert_eq!(
                from_ranges(text, &ranges),
                [Block {
                    header: 0,
                    last: 1,
                    closer: Some(2),
                }],
                "{ranges:?}"
            );
        }
    }

    /// Review of #48: Fold All builds its folds in one pass and badges keep their
    /// display line from the projection; both agree with folding block by block and with
    /// counting the lines of the display text.
    #[test]
    fn fold_all_in_one_pass_matches_folding_block_by_block() {
        let text: String = (0..300)
            .map(|i| match i % 3 {
                0 => format!("fn f{i}() {{\n    {i};\n}}\n"),
                1 => format!("if x{i}:\n    a\n    b\n"),
                _ => format!("g{i}();\n"),
            })
            .collect();
        let lines = Lines::new(&text);
        let found = blocks(&text);
        let mut one_pass = folded(&text, &[0]);
        assert!(one_pass.fold_all(&text, &lines, &found));
        let mut by_block = folded(&text, &[0]);
        for block in &found {
            by_block.fold(&text, &lines, *block);
        }
        assert_eq!(one_pass.list, by_block.list);
        let view = Projection::new(&text, &one_pass);
        let badges = view.badges();
        assert_eq!(badges.len(), 200);
        for badge in badges {
            assert_eq!(badge.line, display_line_of(view.text(), badge.at));
        }
    }

    /// Review of #48: with an outer block already folded, Fold All skips the blocks
    /// inside it without hashing their text, which nested deeply is quadratic.
    #[test]
    fn fold_all_skips_what_an_old_fold_holds_without_hashing_it() {
        let text: String = (0..1200)
            .map(|depth| format!("{}a\n", " ".repeat(depth)))
            .collect();
        let lines = Lines::new(&text);
        let found = blocks(&text);
        assert_eq!(found.len(), 1199);
        let mut folds = folded(&text, &[0]);
        let started = std::time::Instant::now();
        assert!(
            !folds.fold_all(&text, &lines, &found),
            "everything is inside"
        );
        let took = started.elapsed();
        assert_eq!(folds.list.len(), 1);
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    /// Review of #48: cutting a folded function whose body another function shares does
    /// not close the other one, nor does it when the same update gives the other one that
    /// body: the hidden text alone does not tell which block it was.
    #[test]
    fn a_deleted_fold_does_not_move_to_a_twin_body() {
        let text = "fn a() {\n    x();\n}\nfn b() {\n    x();\n}\n";
        let mut folds = folded(text, &[0]);
        folds.follow(text, "fn b() {\n    x();\n}\n");
        assert!(folds.is_empty(), "{:?}", folds.list);
        let text = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
        let mut folds = folded(text, &[0]);
        folds.follow(text, "fn b() {\n    x();\n}\n");
        assert!(folds.is_empty(), "{:?}", folds.list);
        // With its header line unchanged a moved fold is still found.
        let mut folds = folded(text, &[0]);
        let moved = "// note\nfn b() {\n    y();\n}\nfn a() {\n    x();\n}\n";
        folds.follow(text, moved);
        assert_eq!(
            Projection::new(moved, &folds).text(),
            "// note\nfn b() {\n    y();\n}\nfn a() {}\n"
        );
    }

    /// Review of #48: with CRLF line endings the collapse point is before the whole line
    /// ending, so text typed there goes before `\r\n`, as with `\n`.
    #[test]
    fn a_fold_starts_before_a_crlf_line_ending() {
        for (text, header, typed) in [
            (
                "fn a() {\r\n    x();\r\n}\n",
                "fn a() {}\n",
                "fn a() {X\r\n    x();\r\n}\n",
            ),
            (
                "if x:\r\n    a\r\nnext\r\n",
                "if x:\r\nnext\r\n",
                "if x:X\r\n    a\r\nnext\r\n",
            ),
            (
                "fn a() {\n    x();\n}\n",
                "fn a() {}\n",
                "fn a() {X\n    x();\n}\n",
            ),
        ] {
            let folds = folded(text, &[0]);
            let view = Projection::new(text, &folds);
            assert_eq!(view.text(), header, "{text:?}");
            let at = text.find(['\r', '\n']).expect("a line break");
            let Reconcile::Edit(edit) = view.replace(&Change {
                start: at,
                end: at,
                text: "X".into(),
            }) else {
                panic!("an edit");
            };
            let mut real = text.to_owned();
            edit.apply(&mut real);
            assert_eq!(real, typed, "{text:?}");
            let lines = Lines::new(text);
            assert!(folds.is_folded(&lines, 0), "{text:?}");
        }
    }

    fn folded(text: &str, headers: &[usize]) -> Folds {
        let lines = Lines::new(text);
        let found = blocks(text);
        let mut folds = Folds::default();
        for header in headers {
            assert!(folds.toggle(text, &lines, &found, *header), "fold {header}");
        }
        folds
    }

    fn block(header: usize, last: usize, closer: Option<usize>) -> Block {
        Block {
            header,
            last,
            closer,
        }
    }

    #[test]
    fn blocks_follow_the_indentation_and_know_their_closers() {
        assert_eq!(
            blocks(SAMPLE),
            [
                block(2, 7, Some(8)),
                block(5, 6, Some(7)),
                block(10, 11, Some(12)),
            ]
        );
        assert_eq!(
            blocks(BRANCHES),
            [block(0, 1, Some(2)), block(2, 3, Some(4))]
        );
    }

    #[test]
    fn blocks_without_a_matching_closer_stay_plain() {
        assert_eq!(
            blocks(PYTHON),
            [block(0, 4, None), block(3, 4, None)],
            "indentation only"
        );
        // A comment after the bracket, or a different bracket, is no opener.
        assert_eq!(blocks("fn a() { // note\n    b();\n}\n")[0].closer, None);
        assert_eq!(blocks("a(\n    b,\n}\n")[0].closer, None);
        assert_eq!(blocks("a(\n    b,\n)\n")[0].closer, Some(2));
        assert_eq!(blocks("a\nb\nc\n"), []);
        assert_eq!(blocks(""), []);
    }

    #[test]
    fn a_closed_fold_puts_the_closer_on_the_header_line() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        assert_eq!(
            view.text(),
            "use std::fmt;\n\nfn one() {}\n\nfn two() {\n    let b = 2;\n}\n"
        );
        assert_eq!(view.line_count(), 8);
        assert_eq!(view.real_line(3), 9);
        assert_eq!(
            view.display_line(8),
            2,
            "the closer shares the header's line"
        );
        assert_eq!(view.display_line(5), 2, "a hidden line gives its header");
        assert_eq!(
            view.badges(),
            [Badge {
                line: 2,
                at: 25,
                hidden: 5,
                kind: Kind::Closed,
                fold: 0
            }]
        );
    }

    #[test]
    fn a_plain_fold_leaves_the_next_line_below_the_header() {
        let folds = folded(PYTHON, &[0]);
        let view = Projection::new(PYTHON, &folds);
        assert_eq!(view.text(), "def f():\n");
        assert_eq!(view.badges()[0].kind, Kind::Plain);
        assert_eq!(view.badges()[0].hidden, 4);
        let folds = folded(PYTHON, &[3]);
        assert_eq!(
            Projection::new(PYTHON, &folds).text(),
            "def f():\n\tx = 1\n\n\tif x:\n"
        );
        let text = "def f():\n    pass";
        let folds = folded(text, &[0]);
        assert_eq!(
            Projection::new(text, &folds).text(),
            "def f():",
            "a body that ends the file without a line break folds too"
        );
    }

    #[test]
    fn offsets_inside_a_fold_land_on_the_collapse_point_and_come_back_to_its_start() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let lines = Lines::new(SAMPLE);
        let (start, end) = (lines.end(2), lines.start(8));
        let point = view.to_display(start);
        assert_eq!(point, 25);
        for inside in [start, start + 5, end - 1, end] {
            assert_eq!(view.to_display(inside), point, "{inside}");
        }
        assert_eq!(view.to_real(point), start);
        assert_eq!(
            view.hidden_at(start),
            None,
            "right after the header is visible"
        );
        assert_eq!(view.hidden_at(start + 1), Some(0));
        assert_eq!(view.hidden_at(end), None, "before the closer is visible");
        assert_eq!(view.to_display(end + 1), point + 1);
        for real in (0..=start).chain(end + 1..SAMPLE.chars().count()) {
            assert_eq!(view.to_real(view.to_display(real)), real, "{real}");
        }
    }

    #[test]
    fn the_end_of_a_plain_fold_is_hidden_and_the_next_line_is_not() {
        let folds = folded(PYTHON, &[0]);
        let view = Projection::new(PYTHON, &folds);
        let lines = Lines::new(PYTHON);
        assert_eq!(view.hidden_at(lines.end(4)), Some(0));
        assert_eq!(view.hidden_at(lines.end(0)), None);
        assert_eq!(view.to_display(lines.end(4)), 8);
    }

    #[test]
    fn typing_next_to_the_collapse_point_never_takes_the_hidden_text() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let lines = Lines::new(SAMPLE);
        let (start, end) = (lines.end(2), lines.start(8));
        let point = view.to_display(start);
        let real = |a, b| {
            let range = view.range_to_real(a, b);
            (range.start, range.end)
        };
        assert_eq!(real(point, point), (start, start), "an insertion");
        assert_eq!(real(point - 1, point), (start - 1, start), "the opener");
        assert_eq!(real(point, point + 1), (end, end + 1), "the closer");
        assert_eq!(
            real(point - 1, point + 1),
            (start - 1, end + 1),
            "across the point"
        );
    }

    #[test]
    fn folding_refuses_what_has_no_body_or_is_already_hidden() {
        let mut again = folded(SAMPLE, &[2]);
        let lines = Lines::new(SAMPLE);
        assert!(!again.fold(SAMPLE, &lines, block(5, 6, Some(7))));
        assert!(!again.toggle(SAMPLE, &lines, &blocks(SAMPLE), 99));
        assert!(!again.fold(SAMPLE, &lines, block(0, 0, None)));
    }

    #[test]
    fn folding_an_outer_block_swallows_the_inner_fold() {
        let mut folds = folded(SAMPLE, &[5, 2]);
        assert_eq!(folds.list.len(), 1);
        let lines = Lines::new(SAMPLE);
        assert!(folds.is_folded(&lines, 2));
        assert!(!folds.is_folded(&lines, 5));
        assert!(folds.toggle(SAMPLE, &lines, &blocks(SAMPLE), 2));
        assert!(folds.is_empty());
    }

    #[test]
    fn fold_all_takes_the_outermost_blocks_only() {
        let lines = Lines::new(SAMPLE);
        let mut folds = Folds::default();
        assert!(folds.fold_all(SAMPLE, &lines, &blocks(SAMPLE)));
        assert!(folds.is_folded(&lines, 2) && folds.is_folded(&lines, 10));
        assert_eq!(folds.list.len(), 2);
        assert!(folds.unfold_all());
        assert!(!folds.unfold_all());
    }

    #[test]
    fn two_folds_can_share_one_display_line() {
        let folds = folded(BRANCHES, &[0, 2]);
        let view = Projection::new(BRANCHES, &folds);
        assert_eq!(view.text(), "if x {} else {}\nafter();\n");
        let badges = view.badges();
        assert_eq!((badges[0].line, badges[0].at), (0, 6));
        assert_eq!((badges[1].line, badges[1].at), (0, 14));
        assert_eq!(view.line_count(), 3);
        assert_eq!(view.real_line(1), 5);
        // Unfolding one leaves the other in place.
        let mut folds = folds;
        assert!(folds.unfold_index(0));
        assert_eq!(
            Projection::new(BRANCHES, &folds).text(),
            "if x {\n    a();\n} else {}\nafter();\n"
        );
    }

    #[test]
    fn folds_follow_edits_around_them_and_drop_when_touched() {
        let mut text = SAMPLE.to_owned();
        let mut folds = folded(&text, &[2, 10]);
        let before = text.clone();
        text.insert_str(0, "// top\n");
        folds.follow(&before, &text);
        assert_eq!(folds.list.len(), 2);
        let view = Projection::new(&text, &folds);
        assert!(view.text().starts_with("// top\nuse std"));
        assert_eq!(view.badges().len(), 2);
        // An edit inside the first fold unfolds just that one.
        let before = text.clone();
        let inside = text.find("let a").expect("inside the first block");
        text.insert_str(inside, "mut ");
        folds.follow(&before, &text);
        assert_eq!(folds.list.len(), 1);
        // A change that replaces everything drops the rest.
        let mut moved = text.clone();
        moved.replace_range(.., "x\n");
        folds.follow(&text, &moved);
        assert!(folds.is_empty());
    }

    #[test]
    fn edits_on_both_sides_of_a_fold_keep_it() {
        let mut text = SAMPLE.to_owned();
        let mut folds = folded(&text, &[2]);
        let before = text.clone();
        // Two carets: one above the fold, one below it.
        text = text.replacen("use std", "pub use std", 1);
        text = text.replacen("let b = 2", "let b = 3", 1);
        folds.follow(&before, &text);
        assert_eq!(folds.list.len(), 1, "the hidden text did not change");
        let view = Projection::new(&text, &folds);
        assert!(view.text().contains("fn one() {}"), "{}", view.text());
        // An edit of the hidden text in the same change drops it.
        let before = text.clone();
        text = text
            .replacen("pub use", "use", 1)
            .replacen("let a = 1", "let a = 9", 1);
        folds.follow(&before, &text);
        assert!(folds.is_empty());
    }

    #[test]
    fn a_fold_that_occurs_twice_is_not_guessed() {
        let twin = "fn a() {\n    x();\n}\nfn a() {\n    x();\n}\n";
        // One edit above both copies is exact: the fold stays on the first copy.
        let mut folds = folded(twin, &[0]);
        let above = format!("z();\n{twin}");
        folds.follow(twin, &above);
        assert!(folds.is_folded(&Lines::new(&above), 1));
        // Two edits far apart span both copies, which cannot be told apart afterwards.
        let mut folds = folded(twin, &[0]);
        folds.follow(twin, &format!("z();\n{twin}y();\n"));
        assert!(folds.is_empty());
    }

    #[test]
    fn a_line_break_typed_at_the_end_of_the_header_keeps_the_fold() {
        let mut folds = folded(SAMPLE, &[2]);
        let at = SAMPLE.find("fn one() {").expect("header") + "fn one() {".len();
        let mut text = SAMPLE.to_owned();
        text.insert(at, '\n');
        folds.follow(SAMPLE, &text);
        assert_eq!(folds.list.len(), 1);
        let view = Projection::new(&text, &folds);
        assert!(view.text().contains("fn one() {\n}\n"), "{}", view.text());
    }

    #[test]
    fn display_edits_reach_the_real_text() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let after = view.text().replace("fn two", "fn three");
        let Reconcile::Edit(edit) = view.reconcile(&after) else {
            panic!("an ordinary edit");
        };
        let mut real = SAMPLE.to_owned();
        edit.apply(&mut real);
        assert_eq!(real, SAMPLE.replace("fn two", "fn three"));
        assert_eq!(view.reconcile(view.text()), Reconcile::Same);
    }

    #[test]
    fn typing_after_the_header_goes_after_it_and_before_the_hidden_lines() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let header = view.text().find("{}").expect("the header") + 1;
        let after = format!(
            "{} // note{}",
            &view.text()[..header],
            &view.text()[header..]
        );
        let Reconcile::Edit(edit) = view.reconcile(&after) else {
            panic!("an edit");
        };
        let mut real = SAMPLE.to_owned();
        edit.apply(&mut real);
        assert!(real.contains("fn one() { // note\n    let a"), "{real}");
        let mut next = folds;
        next.apply_edit(edit.start, edit.end, edit.text.chars().count());
        assert_eq!(Projection::new(&real, &next).text(), after);
    }

    #[test]
    fn removing_the_opener_or_closer_of_a_closed_fold_keeps_the_hidden_lines() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        for removed in ["{}", "{}"] {
            let after = view.text().replacen(removed, &removed[..1], 1);
            let Reconcile::Edit(edit) = view.reconcile(&after) else {
                panic!("an edit");
            };
            let mut real = SAMPLE.to_owned();
            edit.apply(&mut real);
            assert!(real.contains("println"), "{real}");
            assert_eq!(real.matches('}').count(), SAMPLE.matches('}').count() - 1);
        }
    }

    #[test]
    fn a_range_across_the_collapse_point_takes_the_hidden_lines_with_it() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let wide = view.text().replacen("one() {}", "one()", 1);
        let Reconcile::Edit(edit) = view.reconcile(&wide) else {
            panic!("a wide delete");
        };
        let mut real = SAMPLE.to_owned();
        edit.apply(&mut real);
        assert!(!real.contains("println"), "{real}");
        assert!(real.contains("fn one()\n\nfn two"), "{real}");
    }

    #[test]
    fn removing_the_line_break_after_a_plain_fold_unfolds_instead() {
        let folds = folded(PYTHON, &[3]);
        let view = Projection::new(PYTHON, &folds);
        assert_eq!(view.text(), "def f():\n\tx = 1\n\n\tif x:\n");
        let joined = view.text().replace("if x:\n", "if x:");
        assert_eq!(view.reconcile(&joined), Reconcile::Unfold(0));
        // Typing at the end of the header goes to the end of the header.
        let commented = view.text().replace("if x:", "if x:  # why");
        let Reconcile::Edit(edit) = view.reconcile(&commented) else {
            panic!("an edit");
        };
        let mut real = PYTHON.to_owned();
        edit.apply(&mut real);
        assert_eq!(real, PYTHON.replace("if x:", "if x:  # why"));
    }

    fn random_edit(seed: &mut u64, text: &str, inserts: &[&str]) -> String {
        let mut next = |bound: usize| {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(*seed >> 33).expect("fits") % bound.max(1)
        };
        let mut chars: Vec<char> = text.chars().collect();
        let at = next(chars.len() + 1);
        let end = (at + next(8)).min(chars.len());
        let insert: Vec<char> = inserts[next(inserts.len())].chars().collect();
        chars.splice(at..end, insert);
        chars.into_iter().collect()
    }

    /// Random display edits with random folds of both kinds: the edited display text
    /// always comes back from the real text and the folds that follow it.
    #[test]
    fn reconciled_edits_reproduce_the_display_text() {
        let mut seed: u64 = 99;
        let inserts = ["x", "\n", "}", " ", "ab\ncd", "", "{"];
        let text = format!("{SAMPLE}\n{BRANCHES}\n{PYTHON}");
        let found = blocks(&text);
        let lines = Lines::new(&text);
        let (mut applied, mut unfolded) = (0, 0);
        for round in 0..1500 {
            let mut folds = Folds::default();
            let mut pick = round;
            for _ in 0..3 {
                pick = pick * 7 + 3;
                folds.toggle(&text, &lines, &found, found[pick % found.len()].header);
            }
            let view = Projection::new(&text, &folds);
            let after = random_edit(&mut seed, view.text(), &inserts);
            match view.reconcile(&after) {
                Reconcile::Same => assert_eq!(after, view.text()),
                Reconcile::Unfold(fold) => {
                    assert!(fold < folds.list.len());
                    unfolded += 1;
                }
                Reconcile::Edit(edit) => {
                    let mut real = text.clone();
                    edit.apply(&mut real);
                    let mut moved = folds.clone();
                    moved.apply_edit(edit.start, edit.end, edit.text.chars().count());
                    assert_eq!(
                        Projection::new(&real, &moved).text(),
                        after,
                        "round {round}: {edit:?}"
                    );
                    moved.validate(&real);
                    let mut followed = folds.clone();
                    followed.follow(&text, &real);
                    for fold in &moved.list {
                        assert!(
                            followed.list.contains(fold),
                            "round {round}: {fold:?}\nedit {edit:?}\nfolds {:?}\nreal {real:?}",
                            folds.list
                        );
                    }
                    applied += 1;
                }
            }
        }
        assert!(applied > 700, "{applied} edits, {unfolded} unfolds");
    }

    /// Several edits in one change, anywhere in the text: every fold whose header line
    /// and hidden text occur exactly once afterwards is kept, wherever its text went.
    #[test]
    fn follow_keeps_every_fold_that_the_edits_leave_alone() {
        let mut seed: u64 = 7;
        let inserts = ["x", "\n", "// c\n", "y();"];
        let text = format!("{SAMPLE}\n{BRANCHES}\n{PYTHON}\nlast();\n");
        let found = blocks(&text);
        let lines = Lines::new(&text);
        let mut checked = 0;
        for round in 0..600 {
            let mut folds = Folds::default();
            for header in [2, 10, 14, 16] {
                folds.toggle(&text, &lines, &found, header);
            }
            let mut new = text.clone();
            for _ in 0..=round % 3 {
                new = random_edit(&mut seed, &new, &inserts);
            }
            let mut followed = folds.clone();
            followed.follow(&text, &new);
            let chars: Vec<char> = new.chars().collect();
            for fold in &followed.list {
                assert!(
                    well_formed(&chars, fold.start, fold.end, fold.kind)
                        && fold.closed_at(&chars, fold.end),
                    "round {round}: {fold:?}"
                );
                assert_eq!(
                    hash_chars(chars[fold.start..fold.end].iter().copied()),
                    fold.hash,
                    "round {round}"
                );
            }
            for fold in &folds.list {
                let start = lines.start(lines.line(fold.start));
                let needle: String = text.chars().skip(start).take(fold.end - start).collect();
                let at = new.find(&needle);
                if new.matches(&needle).count() != 1 {
                    continue;
                }
                let begin = new[..at.expect("one match")].chars().count();
                let (s, e) = (begin + fold.start - start, begin + fold.end - start);
                // A fold whose closing bracket an edit replaced is dropped too.
                if !well_formed(&chars, s, e, fold.kind) || !fold.closed_at(&chars, e) {
                    continue;
                }
                assert!(
                    followed
                        .list
                        .iter()
                        .any(|kept| kept.hash == fold.hash && kept.start == s),
                    "round {round}: lost {needle:?}"
                );
                checked += 1;
            }
        }
        assert!(checked > 500, "only {checked} folds were checked");
    }
}

#[cfg(test)]
mod layout {
    use crate::RunUiQuiet as _;
    use egui::text::{CCursor, LayoutJob};
    use egui::{Context, FontId, RawInput, TextFormat};

    /// The in-line badge is a gap before the closing bracket: a section laid out with
    /// leading space moves right without any change to the text or to the indices.
    #[test]
    fn leading_space_gaps_a_row_without_changing_its_text() {
        let ctx = Context::default();
        let _ = ctx.run_ui_quiet(RawInput::default(), |ui| {
            let ctx = &ui.ctx().clone();
            let format = TextFormat {
                font_id: FontId::monospace(14.0),
                ..TextFormat::default()
            };
            let layout = |gap: f32| {
                let mut job = LayoutJob::default();
                job.append("fn a() {", 0.0, format.clone());
                job.append("}", gap, format.clone());
                ctx.fonts_mut(|fonts| fonts.layout_job(job))
            };
            let (plain, gapped) = (layout(0.0), layout(40.0));
            assert_eq!((plain.rows.len(), gapped.rows.len()), (1, 1));
            assert_eq!(gapped.job.text, plain.job.text);
            let x = |galley: &egui::Galley, index: usize| {
                galley.pos_from_cursor(CCursor::new(index)).min.x
            };
            assert!(
                (x(&gapped, 7) - x(&plain, 7)).abs() < 0.01,
                "before the opener"
            );
            // The collapse point (index 8) is drawn after the gap, next to the bracket.
            assert!((x(&gapped, 8) - x(&plain, 8) - 40.0).abs() < 0.01);
            // A click inside the gap lands on the collapse point.
            let click = gapped.cursor_from_pos(egui::vec2(x(&plain, 8) + 20.0, 5.0));
            assert_eq!(click.index.0, 8);
        });
    }
}
