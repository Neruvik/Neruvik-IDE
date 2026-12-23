//! A document's folds together with the display text they produce, kept in step with the
//! real text: the text edit shows and edits the display text, everything else sees the real
//! one.

use crate::carets::Lines;
use crate::folding::{Block, Change, Edit, Folds, Projection, Reconcile, blocks};
use egui::{TextBuffer, text::CharIndex};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The folds of one document and the cached projection of its text.
#[derive(Default)]
pub struct FoldView {
    folds: Folds,
    cache: Option<Cache>,
    /// The blocks of the text with this hash.
    found: Option<(u64, Arc<[Block]>)>,
    /// Hash of the text `blocks` last saw.
    hash: u64,
    /// The blocks a language server reported for the text with this hash.
    reported: Option<(u64, Arc<[Block]>)>,
    /// The text and the time of the last asking.
    asked: Option<(u64, Instant)>,
}

/// What the user asks of the folds at the caret's line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Fold the innermost block around the caret.
    Collapse,
    /// Open the fold whose header the caret is on.
    Expand,
    CollapseAll,
    ExpandAll,
}

struct Cache {
    /// The real text the projection was built from.
    basis: String,
    generation: u64,
    projection: Projection,
}

/// The display text changed: what it was, to carry positions over to the new one.
pub struct Shift {
    /// `None` when nothing was folded before.
    old: Option<Projection>,
}

/// What the widget's edit of the display text came to.
pub enum Settled {
    Same,
    /// Applied to the real text; the projection the edit was made in, for positions that
    /// the widget still holds in the text after the edit.
    Edited(Projection),
    /// A change would have glued hidden text to visible; the fold is open and that change
    /// and the ones after it are dropped. `edited` tells whether earlier changes reached
    /// the real text, and `at` is the real offset where the dropped change was.
    Unfolded {
        edited: bool,
        at: usize,
    },
}

/// The display text the text edit changes, with every change noted in order. One frame can
/// hold several changes (typing, moving, typing again), and only each change on its own
/// says which side of a fold it was on: the difference between the texts before and after
/// the frame would span the fold between them and take its hidden text.
pub struct Recorder<'a> {
    text: &'a mut String,
    changes: Vec<Change>,
    /// The text edit's selection when the frame began, if it selects something.
    selection: Option<Range<usize>>,
    /// The text can be selected and copied but not changed.
    read_only: bool,
}

impl<'a> Recorder<'a> {
    /// Records the changes of `text`; `selection` is the text edit's selection in it
    /// before the frame's input, which typing or pasting replaces.
    pub fn new(text: &'a mut String, selection: Option<Range<usize>>) -> Self {
        Self {
            text,
            changes: Vec::new(),
            selection: selection.filter(|selection| !selection.is_empty()),
            read_only: false,
        }
    }

    /// Refuses every change of `text`.
    pub fn read_only(text: &'a mut String) -> Self {
        Self {
            read_only: true,
            ..Self::new(text, None)
        }
    }

    pub fn into_changes(self) -> Vec<Change> {
        self.changes
    }

    fn replaced_all(&mut self, text: String) {
        let end = self.text.chars().count();
        self.changes.push(Change {
            start: 0,
            end,
            text,
        });
    }
}

impl TextBuffer for Recorder<'_> {
    fn is_mutable(&self) -> bool {
        !self.read_only
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, text: &str, char_index: CharIndex) -> usize {
        if self.read_only {
            return 0;
        }
        let char_index = char_index.0;
        let inserted = self.text.insert_text(text, CharIndex(char_index));
        if inserted == 0 {
            return 0;
        }
        let text: String = text.chars().take(inserted).collect();
        // The text edit replaces a selection by deleting it and inserting where it began:
        // one replacement, so that the new text takes the place of what was selected. At a
        // collapse point a bare insertion goes on the header, and a selection of the
        // closing bracket alone is after the hidden text. Only the selection the frame
        // began with is known to be one: a deletion by a key and typing after it stay two
        // edits.
        match self.changes.as_mut_slice() {
            [only]
                if only.text.is_empty()
                    && only.start == char_index
                    && self.selection == Some(only.start..only.end) =>
            {
                only.text = text;
            }
            _ => self.changes.push(Change {
                start: char_index,
                end: char_index,
                text,
            }),
        }
        inserted
    }

    fn delete_char_range(&mut self, char_range: Range<CharIndex>) {
        if char_range.is_empty() || self.read_only {
            return;
        }
        self.changes.push(Change {
            start: char_range.start.0,
            end: char_range.end.0,
            text: String::new(),
        });
        self.text.delete_char_range(char_range);
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Recorder<'static>>()
    }

    fn clear(&mut self) {
        if self.read_only {
            return;
        }
        self.replaced_all(String::new());
        self.text.clear();
    }

    fn replace_with(&mut self, text: &str) {
        if self.read_only {
            return;
        }
        self.replaced_all(text.to_owned());
        self.text.replace_with(text);
    }

    fn take(&mut self) -> String {
        if self.read_only {
            return self.text.clone();
        }
        self.replaced_all(String::new());
        self.text.take()
    }
}

impl FoldView {
    /// The projection, when anything is folded.
    pub fn projection(&self) -> Option<&Projection> {
        self.cache.as_ref().map(|cache| &cache.projection)
    }

    /// The text the widget shows, when anything is folded.
    pub fn display_text(&self) -> Option<&str> {
        self.projection().map(Projection::text)
    }

    /// The display offset of a real one: the identity while nothing is folded.
    pub fn to_display(&self, real: usize) -> usize {
        self.projection()
            .map_or(real, |projection| projection.to_display(real))
    }

    /// The real offset of a display one: the identity while nothing is folded.
    pub fn to_real(&self, display: usize) -> usize {
        self.projection()
            .map_or(display, |projection| projection.to_real(display))
    }

    /// The real `(anchor, head)` of a display selection: the identity while nothing is
    /// folded.
    pub fn selection_to_real(&self, anchor: usize, head: usize) -> (usize, usize) {
        self.projection().map_or((anchor, head), |projection| {
            projection.selection_to_real(anchor, head)
        })
    }

    /// A display selection of the projection before `shift` as one of the current one:
    /// a range keeps what it selected, an empty one is a caret that a fold puts after its
    /// header.
    pub fn shifted_selection(&self, shift: &Shift, anchor: usize, head: usize) -> (usize, usize) {
        let (anchor, head) = shift
            .old
            .as_ref()
            .map_or((anchor, head), |old| old.selection_to_real(anchor, head));
        (self.to_display(anchor), self.to_display(head))
    }

    /// Brings the folds and the projection up to date with the real text, which may have
    /// changed behind them (formatting, an agent's edit, the carets). `Some` when the
    /// display text may be a different one now.
    pub fn refresh(&mut self, text: &str) -> Option<Shift> {
        let cache = self.cache.take();
        let same = cache.as_ref().is_some_and(|cache| cache.basis == text);
        if let (Some(cache), false) = (&cache, same) {
            self.folds.follow(&cache.basis, text);
        }
        if self.folds.is_empty() {
            return cache.map(|cache| Shift {
                old: Some(cache.projection),
            });
        }
        if same
            && cache
                .as_ref()
                .is_some_and(|c| c.generation == self.folds.generation())
        {
            self.cache = cache;
            return None;
        }
        self.build(text);
        Some(Shift {
            old: cache.map(|cache| cache.projection),
        })
    }

    /// Follows the exact edits that made `text` from the text the folds were last
    /// brought up to date with, instead of looking for each fold again: no fold the edits
    /// leave alone moves. `None` when the edits do not make `text` from it; `refresh`
    /// then follows the change as it finds it.
    pub fn follow_edits(&mut self, edits: &[Edit], text: &str) -> Option<Shift> {
        let basis = &self.cache.as_ref()?.basis;
        if crate::folding::apply_all(basis, edits) != text {
            return None;
        }
        let cache = self.cache.take()?;
        for edit in edits.iter().rev() {
            self.folds
                .apply_edit(edit.start, edit.end, edit.text.chars().count());
        }
        self.folds.validate(text);
        self.build(text);
        Some(Shift {
            old: Some(cache.projection),
        })
    }

    fn build(&mut self, text: &str) {
        self.cache = (!self.folds.is_empty()).then(|| Cache {
            basis: text.to_owned(),
            generation: self.folds.generation(),
            projection: Projection::new(text, &self.folds),
        });
    }

    /// The blocks of the text that can be folded, found again only when it changed.
    pub fn blocks(&mut self, text: &str) -> Arc<[Block]> {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let hash = hasher.finish();
        self.hash = hash;
        if let Some((known, found)) = self
            .reported
            .as_ref()
            .filter(|(_, found)| !found.is_empty())
            && *known == hash
        {
            return Arc::clone(found);
        }
        if let Some((known, found)) = &self.found
            && *known == hash
        {
            return Arc::clone(found);
        }
        let found: Arc<[Block]> = blocks(text).into();
        self.found = Some((hash, Arc::clone(&found)));
        found
    }

    /// Whether the language server has not yet reported blocks for the text `blocks` last
    /// saw; until it does, the blocks come from the indentation.
    pub fn report_pending(&self) -> bool {
        self.reported
            .as_ref()
            .is_none_or(|(known, _)| *known != self.hash)
    }

    /// Whether to ask the server now: for a text not asked about yet, or again after a
    /// while when no answer came (the server may not have been ready).
    pub fn ask_due(&mut self) -> bool {
        let due = self.ask_wait().is_zero();
        if due {
            self.asked = Some((self.hash, Instant::now()));
        }
        due
    }

    /// How long until the server may be asked again about the text `blocks` last saw;
    /// zero when it may be now.
    pub fn ask_wait(&self) -> Duration {
        let pause = Duration::from_secs(3);
        self.asked
            .filter(|(hash, _)| *hash == self.hash)
            .map_or(Duration::ZERO, |(_, at)| pause.saturating_sub(at.elapsed()))
    }

    /// Forgets what a server reported, so that the next server is asked.
    pub fn forget_reports(&mut self) {
        self.reported = None;
        self.asked = None;
    }

    /// The blocks the server reported for `text`; none leaves the indentation's.
    pub fn report(&mut self, text: &str, found: Vec<Block>) {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        self.reported = Some((hasher.finish(), found.into()));
    }

    /// Folds or opens the block whose header is this line; true when it changed.
    pub fn toggle(&mut self, text: &str, header: usize) -> bool {
        let found = self.blocks(text);
        self.folds.toggle(text, &Lines::new(text), &found, header)
    }

    /// Opens the fold with this index of the projection.
    pub fn unfold_index(&mut self, index: usize) -> bool {
        self.folds.unfold_index(index)
    }

    /// Folds exactly these blocks, whatever was folded before.
    pub fn fold_only(&mut self, text: &str, wanted: &[Block]) {
        self.folds.unfold_all();
        self.folds.fold_all(text, &Lines::new(text), wanted);
    }

    /// The header and the last line of every fold of `text`.
    pub fn folded(&self, text: &str) -> Vec<(usize, usize)> {
        if self.folds.is_empty() {
            return Vec::new();
        }
        self.folds.spans(&Lines::new(text))
    }

    /// Changes whenever a fold did.
    pub fn generation(&self) -> u64 {
        self.folds.generation()
    }

    /// Runs a folding command for the caret on `line`; true when a fold changed. The
    /// projection is stale until `refresh`.
    pub fn run(&mut self, text: &str, line: usize, command: Command) -> bool {
        let found = self.blocks(text);
        let lines = Lines::new(text);
        match command {
            Command::Expand => {
                // The caret may be on the closing bracket's line, which shows on its
                // header's row.
                let header = self.projection().map_or(line, |projection| {
                    projection.real_line(projection.display_line(line))
                });
                self.folds.is_folded(&lines, header) && self.toggle(text, header)
            }
            Command::ExpandAll => self.folds.unfold_all(),
            Command::CollapseAll => self.folds.fold_all(text, &lines, &found),
            Command::Collapse => found
                .iter()
                .rev()
                .filter(|block| block.header <= line && line <= block.last)
                .any(|block| self.folds.fold(text, &lines, *block)),
        }
    }

    /// Unfolds what hides the real offset; true when a fold was open there. The
    /// projection is stale until `refresh`.
    pub fn unfold_at(&mut self, real: usize) -> bool {
        self.folds.unfold_at(real)
    }

    /// Takes the widget's edits of the display text into the real text, one change at a
    /// time and each in the display text it was made in. `changes` are the text edit's
    /// changes in order, `shown` the display text after them, `real` the real text before.
    /// Without changes, a different `shown` is taken as one change.
    pub fn settle(&mut self, real: &mut String, changes: &[Change], shown: &str) -> Settled {
        let Some(mut held) = self.projection().cloned() else {
            return Settled::Same;
        };
        let diffed: Vec<Change> = if changes.is_empty() {
            held.change_to(shown).into_iter().collect()
        } else {
            Vec::new()
        };
        let mut edited = false;
        for change in if changes.is_empty() { &diffed } else { changes } {
            match held.replace(change) {
                Reconcile::Same => {}
                Reconcile::Unfold(fold) => {
                    // The changes before this one stay; this and the rest are dropped. The
                    // index is one of `held`, so the fold opens before validation can drop
                    // an earlier fold and move it.
                    let at = held.to_real(change.start);
                    self.folds.unfold_index(fold);
                    self.finish(real);
                    return Settled::Unfolded { edited, at };
                }
                Reconcile::Edit(edit) => {
                    edit.apply(real);
                    self.folds
                        .apply_edit(edit.start, edit.end, edit.text.chars().count());
                    // Still the text the widget holds: only folds the edit touched are
                    // gone, so the next change is placed in it.
                    held = Projection::new(real, &self.folds);
                    edited = true;
                }
            }
        }
        if !edited {
            return Settled::Same;
        }
        debug_assert!(
            held.text() == shown,
            "the edits of the display text must leave it as the widget holds it"
        );
        self.finish(real);
        Settled::Edited(held)
    }

    /// Drops the folds the edits left out of shape; the cache then rests on the new text,
    /// so the next refresh does not look at the same changes again.
    fn finish(&mut self, real: &str) {
        self.folds.validate(real);
        self.build(real);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folding::from_ranges;

    #[test]
    fn reported_blocks_stand_in_for_the_indentation_until_the_text_changes() {
        let text = "a\n  b\n  c\nd\n";
        let mut view = FoldView::default();
        assert_eq!(view.blocks(text).len(), 1);
        assert!(view.report_pending());
        // The server only knows one range, which the indentation does not.
        view.report(text, from_ranges(text, &[(1, 2)]));
        assert_eq!(view.blocks(text)[0].header, 1);
        assert!(!view.report_pending());
        let edited = "a\n  b\n  c\nd\ne\n";
        assert_eq!(view.blocks(edited)[0].header, 0, "the indentation again");
        assert!(view.report_pending());
        // An answer without ranges ends the asking and leaves the indentation.
        view.report(edited, Vec::new());
        assert!(!view.report_pending());
        assert_eq!(view.blocks(edited)[0].header, 0);
    }

    /// Two changes on both sides of a fold, made in one frame through the text edit's
    /// buffer, reach the real text as two insertions and leave the hidden text whole.
    #[test]
    fn changes_on_both_sides_of_a_fold_in_one_frame_keep_the_hidden_text() {
        let text = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
        let mut view = FoldView::default();
        assert!(view.run(text, 0, Command::CollapseAll));
        assert!(view.refresh(text).is_some());
        let mut shown = view.display_text().expect("folded").to_owned();
        assert_eq!(shown, "fn a() {}\nfn b() {}\n");
        let mut recorder = Recorder::new(&mut shown, None);
        recorder.insert_text("X", CharIndex(0));
        recorder.insert_text("Y", CharIndex(11));
        let changes = recorder.into_changes();
        assert_eq!(shown, "Xfn a() {}\nYfn b() {}\n");
        let mut real = text.to_owned();
        assert!(matches!(
            view.settle(&mut real, &changes, &shown),
            Settled::Edited(_)
        ));
        assert_eq!(real, "Xfn a() {\n    x();\n}\nYfn b() {\n    y();\n}\n");
        assert_eq!(view.display_text(), Some("Xfn a() {}\nYfn b() {}\n"));
        // Seen as one difference, the same frame would have spanned the fold.
        let mut view = FoldView::default();
        assert!(view.run(text, 0, Command::CollapseAll));
        view.refresh(text);
        let mut diffed = text.to_owned();
        view.settle(&mut diffed, &[], &shown);
        assert!(!diffed.contains("x();"), "{diffed:?}");
    }

    /// The display text of `text` with these headers folded, and the view showing it.
    fn shown(text: &str, headers: &[usize]) -> (FoldView, String) {
        let mut view = FoldView::default();
        for header in headers {
            assert!(view.toggle(text, *header), "fold {header}");
        }
        view.refresh(text);
        let shown = view.display_text().expect("folded").to_owned();
        (view, shown)
    }

    /// Review of #48: pasting over a selection of the closing bracket alone is a
    /// deletion and an insertion at the collapse point; the pasted text replaces the
    /// bracket, after the hidden text, not on the header.
    #[test]
    fn pasting_over_the_closing_bracket_replaces_the_bracket() {
        let text = "fn f() {\n    body();\n}\n";
        let (mut view, mut shown) = shown(text, &[0]);
        assert_eq!(shown, "fn f() {}\n");
        let mut recorder = Recorder::new(&mut shown, Some(8..9));
        recorder.delete_char_range(CharIndex(8)..CharIndex(9));
        recorder.insert_text("X", CharIndex(8));
        let changes = recorder.into_changes();
        let mut real = text.to_owned();
        view.settle(&mut real, &changes, &shown);
        assert_eq!(real, "fn f() {\n    body();\nX\n");
        // A bare insertion at the collapse point still goes on the header.
        let (mut view, mut shown) = self::shown(text, &[0]);
        let mut recorder = Recorder::new(&mut shown, None);
        recorder.insert_text("X", CharIndex(8));
        let changes = recorder.into_changes();
        let mut real = text.to_owned();
        view.settle(&mut real, &changes, &shown);
        assert_eq!(real, "fn f() {X\n    body();\n}\n");
    }

    /// Review of #48: Delete at the collapse point and then typing, in one frame, are two
    /// edits, not a replacement: the bracket goes and the typed text stays on the header,
    /// where the caret was.
    #[test]
    fn delete_then_typing_at_the_collapse_point_is_not_a_replacement() {
        let text = "fn f() {\n    body();\n}\n";
        let (mut view, mut shown) = shown(text, &[0]);
        let mut recorder = Recorder::new(&mut shown, None);
        recorder.delete_char_range(CharIndex(8)..CharIndex(9));
        recorder.insert_text("X", CharIndex(8));
        let changes = recorder.into_changes();
        let mut real = text.to_owned();
        view.settle(&mut real, &changes, &shown);
        assert_eq!(real, "fn f() {X\n    body();\n\n");
    }

    /// Review of #48: with a closed fold above a plain one, deleting the closed fold's
    /// bracket and then the line break after the plain fold in one frame opens the plain
    /// fold, although dropping the closed one moves it to another index.
    #[test]
    fn the_fold_an_edit_would_glue_opens_after_an_earlier_fold_is_dropped() {
        let text = "fn f() {\n    a();\n}\nif x:\n    b\nnext\n";
        let (mut view, mut shown) = shown(text, &[0, 3]);
        assert_eq!(shown, "fn f() {}\nif x:\nnext\n");
        let mut recorder = Recorder::new(&mut shown, None);
        recorder.delete_char_range(CharIndex(8)..CharIndex(9));
        let glue = "fn f() {\nif x:".chars().count();
        recorder.delete_char_range(CharIndex(glue)..CharIndex(glue + 1));
        let changes = recorder.into_changes();
        let mut real = text.to_owned();
        let settled = view.settle(&mut real, &changes, &shown);
        assert!(matches!(settled, Settled::Unfolded { .. }));
        assert_eq!(real, "fn f() {\n    a();\n\nif x:\n    b\nnext\n");
        assert!(view.display_text().is_none(), "both folds are open");
    }

    /// Review of #48: an edit applied before a later one is dropped for an unfold is
    /// still reported, with where the dropped one was.
    #[test]
    fn an_unfold_after_an_applied_edit_reports_the_edit() {
        let text = "if x:\n    b\nnext\n";
        let (mut view, mut shown) = shown(text, &[0]);
        assert_eq!(shown, "if x:\nnext\n");
        let mut recorder = Recorder::new(&mut shown, None);
        recorder.insert_text("z", CharIndex(5));
        recorder.delete_char_range(CharIndex(6)..CharIndex(7));
        let changes = recorder.into_changes();
        let mut real = text.to_owned();
        let settled = view.settle(&mut real, &changes, &shown);
        assert_eq!(real, "if x:z\n    b\nnext\n");
        assert!(
            matches!(
                settled,
                Settled::Unfolded {
                    edited: true,
                    at: 6
                }
            ),
            "the insertion was applied and the caret goes after it"
        );
        assert!(view.display_text().is_none());
    }
}
