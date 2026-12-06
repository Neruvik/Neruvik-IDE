//! Code folding: which blocks can fold, which are folded, and the text the editor shows
//! while some are.
//!
//! The editor's text widget never sees hidden lines. It gets the *display text*: the real
//! text with the lines of every folded block cut out. Cutting whole lines keeps the
//! mapping simple: offsets after a fold shift by its length and the fold itself collapses
//! to one display point, the start of the line after it. The `… N lines` badge is painted
//! over the header row, not put in the text, so it never shifts an offset.
//!
//! All offsets are character offsets, like egui's cursors and `crate::carets`.
//!
//! Two rules decide every ambiguous mapping:
//! - a display offset at a fold's collapse point is the real offset *after* the hidden
//!   text, so typing at the start of the line after a fold stays below it;
//! - a real offset inside the hidden text is "inside a fold" and has to be unfolded
//!   before a caret can sit there.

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

/// The blocks of `text` that fold by indentation, ordered by header line.
///
/// A line opens a block when the lines after it are indented deeper. The block ends at the
/// last non-blank line before the indentation comes back, so blank lines at its end and a
/// closing `}` at the header's indentation stay visible.
pub fn blocks(text: &str) -> Vec<Block> {
    let mut found = Vec::new();
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut close =
        |open: &mut Vec<(usize, usize)>, indent: Option<usize>, previous: Option<usize>| {
            while let Some(&(opened, header)) = open.last() {
                if indent.is_some_and(|indent| opened < indent) {
                    break;
                }
                open.pop();
                if let Some(last) = previous.filter(|last| *last > header) {
                    found.push(Block { header, last });
                }
            }
        };
    for (line, content) in text.split('\n').enumerate() {
        let Some(indent) = indent_of(content) else {
            continue;
        };
        close(&mut open, Some(indent), previous);
        open.push((indent, line));
        previous = Some(line);
    }
    close(&mut open, None, previous);
    found.sort_by_key(|block| block.header);
    found
}

/// A folded block: the hidden characters `start..end`, whole lines from the first hidden
/// line's start up to the start of the line after the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fold {
    start: usize,
    end: usize,
    /// Of the hidden text, to notice an edit that moved it.
    hash: u64,
}

fn hash_range(text: &str, start: usize, end: usize) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    for character in text.chars().skip(start).take(end.saturating_sub(start)) {
        hasher.write_u32(u32::from(character));
    }
    hasher.finish()
}

/// The first and one past the last character that differ between two texts, in each.
fn changed_chars(old: &str, new: &str) -> (usize, usize, usize) {
    let (old_len, new_len) = (old.chars().count(), new.chars().count());
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old
        .chars()
        .rev()
        .zip(new.chars().rev())
        .take(old_len.min(new_len) - prefix)
        .take_while(|(a, b)| a == b)
        .count();
    (prefix, old_len - suffix, new_len - suffix)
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

    /// Whether the block under `header` is folded.
    pub fn is_folded(&self, lines: &Lines, header: usize) -> bool {
        header + 1 < lines.count()
            && self
                .list
                .binary_search_by_key(&lines.start(header + 1), |fold| fold.start)
                .is_ok()
    }

    /// Folds a block. False when it cannot: the block already hides inside a fold, or it
    /// reaches the last line and that line has no line break, so a display line would
    /// appear that the text does not have.
    pub fn fold(&mut self, text: &str, lines: &Lines, block: Block) -> bool {
        if block.last <= block.header || block.last + 1 >= lines.count() {
            return false;
        }
        let (start, end) = (lines.start(block.header + 1), lines.start(block.last + 1));
        if self
            .list
            .iter()
            .any(|fold| fold.start <= start && end <= fold.end)
        {
            return false;
        }
        self.list
            .retain(|fold| !(start <= fold.start && fold.end <= end));
        let hash = hash_range(text, start, end);
        let at = self.list.partition_point(|fold| fold.start < start);
        self.list.insert(at, Fold { start, end, hash });
        self.touch();
        true
    }

    /// Folds or unfolds the block under `header`; true when something changed.
    pub fn toggle(&mut self, text: &str, lines: &Lines, found: &[Block], header: usize) -> bool {
        if self.is_folded(lines, header) {
            let start = lines.start(header + 1);
            self.list.retain(|fold| fold.start != start);
            self.touch();
            return true;
        }
        found
            .binary_search_by_key(&header, |block| block.header)
            .is_ok_and(|at| self.fold(text, lines, found[at]))
    }

    /// Folds every outermost block.
    pub fn fold_all(&mut self, text: &str, lines: &Lines, found: &[Block]) -> bool {
        let mut covered = 0;
        let mut changed = false;
        for block in found {
            if block.header < covered {
                continue;
            }
            if self.fold(text, lines, *block) {
                covered = block.last + 1;
                changed = true;
            }
        }
        changed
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
        self.unfold_where(|fold| fold.start <= at && at < fold.end)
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

    fn unfold_where(&mut self, hides: impl Fn(&Fold) -> bool) -> bool {
        let before = self.list.len();
        self.list.retain(|fold| !hides(fold));
        let changed = self.list.len() != before;
        if changed {
            self.touch();
        }
        changed
    }

    /// Keeps the folds in place after the real text changed from `start..end` to
    /// `inserted` characters. Folds before the edit stay, folds after it move, and one the
    /// edit touches is dropped, which unfolds it.
    pub fn apply_edit(&mut self, start: usize, end: usize, inserted: usize) {
        let removed = end - start;
        self.list.retain_mut(|fold| {
            if end <= fold.start {
                fold.start = fold.start - removed + inserted;
                fold.end = fold.end - removed + inserted;
                true
            } else {
                fold.end <= start
            }
        });
        self.touch();
    }

    /// Follows any change of the real text, such as formatting, an agent's edit or undo:
    /// finds the changed part by comparing the texts, then drops folds whose hidden text
    /// is no longer the same.
    pub fn follow(&mut self, old: &str, new: &str) {
        if self.list.is_empty() || old == new {
            return;
        }
        let (start, old_end, new_end) = changed_chars(old, new);
        self.apply_edit(start, old_end, new_end - start);
        let lines = Lines::new(new);
        let before = self.list.len();
        self.list.retain(|fold| {
            fold.end <= lines.total()
                && lines.start(lines.line(fold.start)) == fold.start
                && lines.start(lines.line(fold.end)) == fold.end
                && hash_range(new, fold.start, fold.end) == fold.hash
        });
        if self.list.len() != before {
            self.touch();
        }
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
    /// The edit would join the folded header with the line after it, which would take the
    /// hidden lines with it or leave them orphaned: unfold the fold (by its index) and
    /// drop the edit instead of guessing.
    Unfold(usize),
}

/// A place in the display text where a fold's hidden text was cut out.
#[derive(Clone, Debug)]
struct Cut {
    /// Display offset of the start of the line after the fold.
    at: usize,
    hidden: Range<usize>,
    /// The line that stays visible above the fold.
    header: usize,
    /// How many lines the fold hides.
    lines: usize,
}

/// A fold's marker in the display: where to paint `… N lines`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge {
    /// Display line of the header.
    pub line: usize,
    pub hidden: usize,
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
        let (mut position, mut removed) = (0, 0);
        for fold in &folds.list {
            display.extend(chars.by_ref().take(fold.start.saturating_sub(position)));
            let hidden = fold.end - fold.start;
            let newlines = chars
                .by_ref()
                .take(hidden)
                .filter(|character| *character == '\n')
                .count();
            cuts.push(Cut {
                at: fold.start - removed,
                hidden: fold.start..fold.end,
                header: lines.line(fold.start.saturating_sub(1)),
                lines: newlines,
            });
            removed += hidden;
            position = fold.end;
        }
        display.extend(chars);
        let mut visible = Vec::with_capacity(lines.count());
        let mut next = 0;
        for line in 0..lines.count() {
            let start = lines.start(line);
            while cuts.get(next).is_some_and(|cut| cut.hidden.end <= start) {
                next += 1;
            }
            if cuts.get(next).is_none_or(|cut| cut.hidden.start > start) {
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

    pub fn is_folded(&self) -> bool {
        !self.cuts.is_empty()
    }

    /// The display offset of a real one; a hidden offset lands on its fold's collapse point.
    pub fn to_display(&self, real: usize) -> usize {
        let mut removed = 0;
        for cut in &self.cuts {
            if real < cut.hidden.start {
                break;
            }
            if real < cut.hidden.end {
                return cut.at;
            }
            removed += cut.hidden.len();
        }
        real - removed
    }

    /// The real offset of a display one; a fold's collapse point lands after its hidden text.
    pub fn to_real(&self, display: usize) -> usize {
        let hidden: usize = self
            .cuts
            .iter()
            .take_while(|cut| cut.at <= display)
            .map(|cut| cut.hidden.len())
            .sum();
        display + hidden
    }

    /// The index of the fold that hides the real offset, if any.
    pub fn hidden_at(&self, real: usize) -> Option<usize> {
        self.cuts.iter().position(|cut| cut.hidden.contains(&real))
    }

    pub fn line_count(&self) -> usize {
        self.visible.len()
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

    /// The folds to mark, by header line.
    pub fn badges(&self) -> Vec<Badge> {
        self.cuts
            .iter()
            .enumerate()
            .map(|(fold, cut)| Badge {
                line: self.display_line(cut.header),
                hidden: cut.lines,
                fold,
            })
            .collect()
    }

    /// What the widget's edit means for the real text: the display text `after` replaced
    /// this projection's text.
    pub fn reconcile(&self, after: &str) -> Reconcile {
        if after == self.display {
            return Reconcile::Same;
        }
        let (start, old_end, new_end) = changed_chars(&self.display, after);
        // One character changed, and it is the line break after a fold's header.
        if old_end == start + 1 {
            if let Some(fold) = self.cuts.iter().position(|cut| cut.at == old_end) {
                return Reconcile::Unfold(fold);
            }
        }
        Reconcile::Edit(Edit {
            start: self.to_real(start),
            end: self.to_real(old_end),
            text: after.chars().skip(start).take(new_end - start).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn folded(text: &str, headers: &[usize]) -> Folds {
        let lines = Lines::new(text);
        let found = blocks(text);
        let mut folds = Folds::default();
        for header in headers {
            assert!(folds.toggle(text, &lines, &found, *header), "fold {header}");
        }
        folds
    }

    #[test]
    fn blocks_follow_the_indentation_and_leave_closers_and_blank_lines() {
        let found = blocks(SAMPLE);
        assert_eq!(
            found,
            [
                Block { header: 2, last: 7 },
                Block { header: 5, last: 6 },
                Block {
                    header: 10,
                    last: 11
                },
            ]
        );
    }

    #[test]
    fn blocks_of_python_with_tabs_and_a_block_at_the_end() {
        let text = "def f():\n\tx = 1\n\n\tif x:\n\t\treturn x\n";
        assert_eq!(
            blocks(text),
            [Block { header: 0, last: 4 }, Block { header: 3, last: 4 }]
        );
        assert_eq!(blocks("a\nb\nc\n"), []);
        assert_eq!(blocks(""), []);
    }

    #[test]
    fn display_cuts_whole_lines_and_maps_offsets_both_ways() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        assert_eq!(
            view.text(),
            "use std::fmt;\n\nfn one() {\n}\n\nfn two() {\n    let b = 2;\n}\n"
        );
        assert_eq!(view.line_count(), 9);
        assert_eq!(view.real_line(3), 8);
        assert_eq!(view.display_line(8), 3);
        assert_eq!(view.display_line(5), 2, "a hidden line gives its header");
        assert_eq!(
            view.badges(),
            [Badge {
                line: 2,
                hidden: 5,
                fold: 0
            }]
        );
        let lines = Lines::new(SAMPLE);
        let (hidden_start, hidden_end) = (lines.start(3), lines.start(8));
        assert_eq!(
            view.to_display(hidden_start - 1),
            view.to_display(hidden_start) - 1
        );
        assert_eq!(
            view.to_display(hidden_start + 5),
            view.to_display(hidden_start)
        );
        assert_eq!(view.to_real(view.to_display(hidden_end)), hidden_end);
        assert_eq!(view.hidden_at(hidden_start), Some(0));
        assert_eq!(view.hidden_at(hidden_end), None);
        for real in (0..hidden_start).chain(hidden_end..SAMPLE.chars().count()) {
            assert_eq!(view.to_real(view.to_display(real)), real);
        }
    }

    #[test]
    fn folding_refuses_what_would_invent_a_line() {
        let text = "fn a() {\n    b();";
        let mut folds = Folds::default();
        assert!(!folds.toggle(text, &Lines::new(text), &blocks(text), 0));
        let nested = folded(SAMPLE, &[2]);
        let mut again = nested;
        let lines = Lines::new(SAMPLE);
        assert!(!again.fold(SAMPLE, &lines, Block { header: 5, last: 6 }));
        assert!(!again.toggle(SAMPLE, &lines, &blocks(SAMPLE), 99));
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
        // A change that moves a fold's text without a usable edit drops it too.
        let mut moved = text.clone();
        moved.replace_range(.., "x\n");
        folds.follow(&text, &moved);
        assert!(folds.is_empty());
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
    fn typing_below_a_fold_stays_below_it_and_enter_at_the_header_does_too() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let closer = view.text().find("}\n\nfn two").expect("the closer");
        let after = format!("{}x{}", &view.text()[..closer], &view.text()[closer..]);
        let Reconcile::Edit(edit) = view.reconcile(&after) else {
            panic!("an edit");
        };
        let mut real = SAMPLE.to_owned();
        edit.apply(&mut real);
        assert!(real.contains("    }\nx}\n\nfn two"), "{real}");
        let header_end = view.text().find("{\n}").expect("the header") + 1;
        let after = format!(
            "{}\n{}",
            &view.text()[..header_end],
            &view.text()[header_end..]
        );
        let Reconcile::Edit(edit) = view.reconcile(&after) else {
            panic!("an edit");
        };
        let mut real = SAMPLE.to_owned();
        edit.apply(&mut real);
        let mut next = folds;
        next.apply_edit(edit.start, edit.end, edit.text.chars().count());
        assert_eq!(Projection::new(&real, &next).text(), after);
    }

    #[test]
    fn joining_a_header_with_the_line_below_unfolds_instead() {
        let folds = folded(SAMPLE, &[2]);
        let view = Projection::new(SAMPLE, &folds);
        let joined = view.text().replacen("{\n}", "{}", 1);
        assert_eq!(view.reconcile(&joined), Reconcile::Unfold(0));
        // A larger selection that spans the fold takes the hidden lines with it.
        let wide = view.text().replacen("one() {\n}", "one()", 1);
        let Reconcile::Edit(edit) = view.reconcile(&wide) else {
            panic!("a wide delete");
        };
        let mut real = SAMPLE.to_owned();
        edit.apply(&mut real);
        assert!(!real.contains("println"), "{real}");
        assert!(real.contains("fn one()\n\nfn two"), "{real}");
    }

    /// Random display edits with random folds: the edited display text always comes back
    /// from the real text and the folds that follow it.
    #[test]
    fn reconciled_edits_reproduce_the_display_text() {
        let mut seed: u64 = 99;
        let mut next = move |bound: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).expect("fits") % bound.max(1)
        };
        let inserts = ["x", "\n", "}", " ", "ab\ncd", ""];
        let mut checked = 0;
        for round in 0..400 {
            let lines = Lines::new(SAMPLE);
            let found = blocks(SAMPLE);
            let mut folds = Folds::default();
            for _ in 0..=next(3) {
                folds.toggle(SAMPLE, &lines, &found, found[next(found.len())].header);
            }
            let view = Projection::new(SAMPLE, &folds);
            let mut after: Vec<char> = view.text().chars().collect();
            let at = next(after.len() + 1);
            let end = (at + next(8)).min(after.len());
            let insert: Vec<char> = inserts[next(inserts.len())].chars().collect();
            after.splice(at..end, insert);
            let after: String = after.into_iter().collect();
            match view.reconcile(&after) {
                Reconcile::Same => assert_eq!(after, view.text()),
                Reconcile::Unfold(fold) => assert!(fold < folds.list.len()),
                Reconcile::Edit(edit) => {
                    let mut real = SAMPLE.to_owned();
                    edit.apply(&mut real);
                    let mut next_folds = folds.clone();
                    next_folds.apply_edit(edit.start, edit.end, edit.text.chars().count());
                    assert_eq!(
                        Projection::new(&real, &next_folds).text(),
                        after,
                        "round {round}: {edit:?}"
                    );
                    let mut followed = folds.clone();
                    followed.follow(SAMPLE, &real);
                    assert_eq!(followed.list, next_folds.list, "round {round}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "only {checked} edits were checked");
    }
}
