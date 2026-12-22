//! What one view of a document keeps for itself, apart from the text it shows.

use super::Highlight;
use crate::foldview::FoldView;

/// The caret, the folds and the colored text of one view of a document.
#[derive(Default)]
pub(crate) struct ViewState {
    /// The primary caret, in characters of the real text.
    pub(crate) cursor: usize,
    /// What is folded, and the text the view shows for it.
    pub(crate) folds: FoldView,
    pub(crate) highlight: Option<Highlight>,
}
