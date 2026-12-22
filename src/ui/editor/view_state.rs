//! What one view of a document keeps for itself, apart from the text it shows.

use super::Highlight;
use crate::foldview::FoldView;
use neruvik_editor::spacing::Spacing;

/// Where a view of a document is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Place {
    /// The document's own tab.
    #[default]
    Tab,
    /// The working copy's side of a comparison.
    Compare,
}

/// The caret, the folds and the colored text of one view of a document.
///
/// A document is shown in one place at a time. [`Self::show_in`] puts the state of the place
/// it was in aside, so that each place keeps its own caret and folds.
#[derive(Default)]
pub(crate) struct ViewState {
    pub(crate) place: Place,
    /// The primary caret, in characters of the real text.
    pub(crate) cursor: usize,
    /// What is folded, and the text the view shows for it.
    pub(crate) folds: FoldView,
    pub(crate) highlight: Option<Highlight>,
    /// The layout with the room between its lines, when the view leaves any.
    pub(super) spacing: Spacing,
    aside: Option<Box<Aside>>,
}

/// The state of the place the document is not shown in, and the text it was last for.
struct Aside {
    view: ViewState,
    text: String,
}

/// Whether the document came from another place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arrival {
    Stayed,
    Moved,
}

impl ViewState {
    /// Makes this the state of the document's view in `place`. A place it was not in before
    /// starts with the caret where it is now; one it was in has its caret back, at the same
    /// piece of `text` as before the edits since then.
    pub(super) fn show_in(&mut self, place: Place, text: &str) -> Arrival {
        if self.place == place {
            return Arrival::Stayed;
        }
        let next = match self.aside.take() {
            Some(aside) => {
                let mut view = aside.view;
                view.cursor = carried(view.cursor, &aside.text, text);
                view
            }
            None => Self {
                place,
                cursor: self.cursor,
                ..Self::default()
            },
        };
        let view = std::mem::replace(self, next);
        self.aside = Some(Box::new(Aside {
            view,
            text: text.to_owned(),
        }));
        Arrival::Moved
    }

    /// Forgets what a server reported to fold, in every place.
    pub(crate) fn forget_reports(&mut self) {
        self.folds.forget_reports();
        if let Some(aside) = &mut self.aside {
            aside.view.folds.forget_reports();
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
        assert_eq!(view.show_in(Place::Tab, "abcd"), Arrival::Stayed);
        assert_eq!(view.show_in(Place::Compare, "abcd"), Arrival::Moved);
        assert_eq!(view.cursor, 3, "a new place starts at the same caret");
        view.cursor = 0;
        view.show_in(Place::Tab, "XXabcd");
        assert_eq!(view.cursor, 5, "the caret stays with its text");
        view.show_in(Place::Compare, "XXabcd");
        assert_eq!((view.place, view.cursor), (Place::Compare, 0));
    }
}
