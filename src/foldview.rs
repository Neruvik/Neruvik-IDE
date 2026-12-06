//! A document's folds together with the display text they produce, kept in step with the
//! real text: the text edit shows and edits the display text, everything else sees the real
//! one.

use crate::carets::Lines;
use crate::folding::{blocks, Block, Edit, Folds, Projection, Reconcile};
use std::hash::{DefaultHasher, Hash, Hasher};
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
    /// The edit would have glued hidden text to visible; the fold is open and the edit is
    /// dropped.
    Unfolded,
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

    /// A display offset of the projection before `shift` as one of the current one.
    pub fn shifted(&self, shift: &Shift, display: usize) -> usize {
        let real = shift
            .old
            .as_ref()
            .map_or(display, |old| old.to_real(display));
        self.to_display(real)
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
        {
            if *known == hash {
                return Arc::clone(found);
            }
        }
        if let Some((known, found)) = &self.found {
            if *known == hash {
                return Arc::clone(found);
            }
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
        let due = self
            .asked
            .is_none_or(|(hash, at)| hash != self.hash || at.elapsed() > Duration::from_secs(3));
        if due {
            self.asked = Some((self.hash, Instant::now()));
        }
        due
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

    /// Runs a folding command for the caret on `line`; true when a fold changed. The
    /// projection is stale until `refresh`.
    pub fn run(&mut self, text: &str, line: usize, command: Command) -> bool {
        let found = self.blocks(text);
        let lines = Lines::new(text);
        match command {
            Command::Expand => self.folds.is_folded(&lines, line) && self.toggle(text, line),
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

    /// Takes the widget's edit of the display text into the real text. `shown` is the
    /// display text after the widget ran; `real` the real text before.
    pub fn settle(&mut self, real: &mut String, shown: &str) -> Settled {
        let Some(projection) = self.projection() else {
            return Settled::Same;
        };
        match projection.reconcile(shown) {
            Reconcile::Same => Settled::Same,
            Reconcile::Unfold(fold) => {
                self.folds.unfold_index(fold);
                self.refresh(real);
                Settled::Unfolded
            }
            Reconcile::Edit(edit) => Settled::Edited(self.commit(real, &edit, shown)),
        }
    }

    /// Applies exactly this edit; the cache then rests on the new text, so the next
    /// refresh does not look at the same change again.
    fn commit(&mut self, real: &mut String, edit: &Edit, shown: &str) -> Projection {
        edit.apply(real);
        self.folds
            .apply_edit(edit.start, edit.end, edit.text.chars().count());
        // Still the text the widget holds: only folds the edit touched are gone.
        let held = Projection::new(real, &self.folds);
        debug_assert!(
            held.text() == shown,
            "an edit of the display text must leave it as the widget holds it"
        );
        self.folds.validate(real);
        self.build(real);
        held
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
}
