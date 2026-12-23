//! What one view of a document keeps for itself, apart from the text it shows.

use super::Highlight;
use crate::Completion;
use crate::carets::{Carets, Keys};
use crate::documentation::Part;
use crate::folding::Block;
use crate::foldview::FoldView;
use crate::panes::PaneId;

/// Where a view of a document is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// The document's tab in a pane.
    Tab(PaneId),
    /// The working copy's side of a comparison or of the diff tab.
    Compare,
}

impl Default for Place {
    fn default() -> Self {
        Self::Tab(PaneId::FIRST)
    }
}

/// What one view of a document keeps: the carets, the folds, the colored text and the lists
/// open at the caret.
///
/// The document's current view is the one that is drawn or that commands act on; the others
/// are kept aside. [`Self::show_in`] makes another one current, so that each place keeps its
/// own caret and folds.
#[derive(Default)]
pub(crate) struct ViewState {
    pub(crate) place: Place,
    /// The primary caret, in characters of the real text.
    pub(crate) cursor: usize,
    /// All the carets while there are several, and their gestures.
    pub(crate) carets: Carets,
    /// What is folded, and the text the view shows for it.
    pub(crate) folds: FoldView,
    pub(crate) highlight: Option<Highlight>,
    /// The comparison whose unchanged lines are folded in this view.
    pub(crate) folded_for: Option<u64>,
    /// The suggestions listed at the caret.
    pub(crate) completion: Completion,
    /// The documentation the last hover request brought.
    pub(crate) hover: Option<Vec<Part>>,
    /// How far a tab's text was scrolled down when last drawn, and where to scroll it next.
    pub(crate) scrolled: f32,
    pub(super) scroll_to: Option<f32>,
    /// The views in other places; those have none of their own.
    aside: Vec<Self>,
    /// The text when the view was put aside.
    seen: String,
}

/// How a view became the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arrival {
    Stayed,
    New,
    /// The view was aside, and the text is the same as then.
    Back,
    /// The view was aside, and the text was edited since.
    Edited,
}

impl ViewState {
    /// Makes this the state of the document's view in `place`. A place it was not in before
    /// starts with the caret where it is now; one it was in has its caret back, at the same
    /// piece of `text` as before the edits since then.
    pub(super) fn show_in(&mut self, place: Place, text: &str) -> Arrival {
        if self.place == place {
            return Arrival::Stayed;
        }
        let mut aside = std::mem::take(&mut self.aside);
        let found = aside.iter().position(|view| view.place == place);
        let (mut next, arrival) = if let Some(index) = found {
            let mut view = aside.swap_remove(index);
            if view.seen == text {
                (view, Arrival::Back)
            } else {
                view.cursor = carried(view.cursor, &view.seen, text);
                // The lists were for the text before.
                view.close_lists();
                (view, Arrival::Edited)
            }
        } else {
            let mut view = Self {
                place,
                cursor: self.cursor,
                ..Self::default()
            };
            view.carets.take_keys(self.carets.keys());
            (view, Arrival::New)
        };
        if self.seen != text {
            text.clone_into(&mut self.seen);
        }
        std::mem::swap(self, &mut next);
        aside.push(next);
        self.aside = aside;
        arrival
    }

    /// Ends what was in progress in this view when commands go on to another one: extra
    /// carets, input held for its next frame, and the lists at the caret. The state of
    /// the carets' keys goes on to the other view.
    pub(crate) fn leave(&mut self) -> Keys {
        self.carets.reset();
        self.carets.later.clear();
        self.close_lists();
        self.carets.keys()
    }

    /// Leaves this view if the document is about to be shown in `place` instead.
    pub(super) fn leave_for(&mut self, place: Place) {
        if self.place == place {
            return;
        }
        let keys = self.leave();
        if let Some(next) = self.aside_in(place) {
            next.carets.take_keys(keys);
        }
    }

    /// Leaves the view kept aside for `place`; as [`Self::leave`].
    pub(super) fn leave_aside(&mut self, place: Place) -> Option<Keys> {
        self.aside_in(place).map(Self::leave)
    }

    /// Drops the views kept aside for places that are gone.
    pub(crate) fn keep_places(&mut self, kept: impl Fn(Place) -> bool) {
        self.aside.retain(|view| kept(view.place));
    }

    /// Scrolls the views kept aside to where `moved` says, given where each one is.
    pub(super) fn scroll_aside(&mut self, moved: impl Fn(&FoldView, f32) -> f32) {
        for view in &mut self.aside {
            view.scroll_to = Some(moved(&view.folds, view.scrolled));
        }
    }

    fn aside_in(&mut self, place: Place) -> Option<&mut Self> {
        self.aside.iter_mut().find(|view| view.place == place)
    }

    fn close_lists(&mut self) {
        self.completion = Completion::default();
        self.hover = None;
    }

    /// Takes the blocks a server reported for `text` to fold, in every place.
    pub(crate) fn report(&mut self, text: &str, blocks: &[Block]) {
        for view in &mut self.aside {
            view.folds.report(text, blocks.to_vec());
        }
        self.folds.report(text, blocks.to_vec());
    }

    /// Forgets what a server reported to fold, in every place.
    pub(crate) fn forget_reports(&mut self) {
        self.folds.forget_reports();
        for view in &mut self.aside {
            view.folds.forget_reports();
        }
    }

    /// Colors the text anew in every place.
    pub(crate) fn forget_colors(&mut self) {
        self.highlight = None;
        for view in &mut self.aside {
            view.highlight = None;
        }
    }
}

/// Where an offset of `before` is in `after`, in characters: text around the edit moves with
/// it, and an offset inside the edit goes to its start.
pub(crate) fn carried(offset: usize, before: &str, after: &str) -> usize {
    let (old, new) = (before.chars().count(), after.chars().count());
    let shared = old.min(new);
    let prefix = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .count();
    if offset <= prefix {
        return offset;
    }
    let suffix = before
        .chars()
        .rev()
        .zip(after.chars().rev())
        .take(shared - prefix)
        .take_while(|(a, b)| a == b)
        .count();
    if offset >= old - suffix {
        new - (old - offset.min(old))
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offset_moves_with_the_text_around_an_edit() {
        assert_eq!(carried(1, "abcd", "abXcd"), 1);
        assert_eq!(carried(3, "abcd", "abXcd"), 4);
        assert_eq!(carried(3, "abcd", "ad"), 1);
        assert_eq!(carried(2, "abcd", "ad"), 1);
        assert_eq!(carried(4, "abcd", ""), 0);
        assert_eq!(carried(9, "aa", "aaa"), 3);
    }

    #[test]
    fn each_place_keeps_its_own_caret() {
        let mut view = ViewState {
            cursor: 3,
            ..ViewState::default()
        };
        assert_eq!(view.show_in(Place::default(), "abcd"), Arrival::Stayed);
        assert_eq!(view.show_in(Place::Compare, "abcd"), Arrival::New);
        assert_eq!(view.cursor, 3, "a new place starts at the same caret");
        view.cursor = 0;
        assert_eq!(view.show_in(Place::default(), "XXabcd"), Arrival::Edited);
        assert_eq!(view.cursor, 5, "the caret stays with its text");
        assert_eq!(view.show_in(Place::Compare, "XXabcd"), Arrival::Back);
        assert_eq!(view.show_in(Place::default(), "XXabcd"), Arrival::Back);
        view.show_in(Place::Compare, "XXabcd");
        assert_eq!((view.place, view.cursor), (Place::Compare, 0));
    }
}
