//! Undo and redo of one document: its text together with all its carets.
//!
//! The editor's text widget keeps its own history, but that one sees only the text it
//! was given and a single cursor. Folded code hides text from it, and several carets
//! are not its business, so the document keeps the history itself, in terms of the real
//! text. The widget never gets the undo and redo keys; `crate::carets` runs them here.

use crate::carets::Caret;
use egui::util::undoer::Undoer;

/// The text and the carets at one point of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    carets: Vec<Caret>,
    text: String,
}

impl Snapshot {
    /// The carets lose the column they remember for moving up and down: moving that way
    /// is not a step of its own.
    pub fn new(text: &str, carets: &[Caret]) -> Self {
        Self {
            carets: carets
                .iter()
                .map(|caret| Caret::range(caret.anchor, caret.head))
                .collect(),
            text: text.to_owned(),
        }
    }

    pub fn into_parts(self) -> (Vec<Caret>, String) {
        (self.carets, self.text)
    }
}

/// The history of one document. It makes a step of every state that stays as it is for a
/// second, like egui's own undoer does for text, and clears what could be redone when the
/// state changes.
#[derive(Debug, Default)]
pub struct Undo {
    history: Undoer<Snapshot>,
}

impl Undo {
    /// Notes the current state; call it every frame the editor has focus, with the time
    /// in seconds.
    pub fn feed(&mut self, time: f64, current: &Snapshot) {
        self.history.feed_state(time, current);
    }

    /// Makes `current` a step at once, before an edit that has to be undone on its own.
    pub fn checkpoint(&mut self, current: &Snapshot) {
        self.history.add_undo(current);
    }

    /// The state to go back to from `current`, if there is one.
    pub fn undo(&mut self, current: &Snapshot) -> Option<Snapshot> {
        self.history.undo(current).cloned()
    }

    /// The state to go forward to from `current`, if there is one.
    pub fn redo(&mut self, current: &Snapshot) -> Option<Snapshot> {
        self.history.redo(current).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, caret: usize) -> Snapshot {
        Snapshot::new(text, &[Caret::at(caret)])
    }

    #[test]
    fn states_that_stay_for_a_second_are_steps() {
        let mut undo = Undo::default();
        undo.feed(0.0, &at("", 0));
        undo.feed(0.1, &at("a", 1));
        undo.feed(0.2, &at("ab", 2));
        // Still changing: no step yet, so undo goes back to the first state.
        assert_eq!(undo.undo(&at("ab", 2)), Some(at("", 0)));
        assert_eq!(undo.redo(&at("", 0)), Some(at("ab", 2)));
        undo.feed(2.0, &at("ab", 2));
        undo.feed(3.5, &at("ab", 2));
        undo.feed(3.6, &at("abc", 3));
        assert_eq!(undo.undo(&at("abc", 3)), Some(at("ab", 2)));
    }

    #[test]
    fn the_column_for_moving_up_and_down_is_not_part_of_a_state() {
        let mut moving = Caret::at(3);
        moving.goal = Some(1);
        assert_eq!(Snapshot::new("abc", &[moving]), at("abc", 3));
    }

    #[test]
    fn several_carets_come_back_with_their_text() {
        let carets = [Caret::at(0), Caret::range(3, 4)];
        let before = Snapshot::new("ab\ncd", &carets);
        let mut undo = Undo::default();
        undo.feed(0.0, &before);
        undo.feed(2.0, &at("xab\nxcd", 1));
        undo.feed(4.0, &at("xab\nxcd", 1));
        let back = undo.undo(&at("xab\nxcd", 1)).expect("a step");
        assert_eq!(back.into_parts(), (carets.to_vec(), "ab\ncd".to_owned()));
    }
}
