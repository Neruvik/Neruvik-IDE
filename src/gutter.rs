//! Marks at the left edge of the editor's gutter, such as the play button of a test or of
//! an HTTP request.
//!
//! The editor draws and dispatches marks without knowing what they are for. A feature
//! adds its own by writing a [`Provider`] that lists the marks of a document, and adding
//! it to [`PROVIDERS`].

use crate::{App, Color32, Context, Document};

/// What a click on a mark does, given the (real) line it sits on.
pub(crate) type Action = fn(&mut App, usize, &Context);

/// One mark at the left edge of a line.
pub(crate) struct GutterMark {
    /// The line of the real text, counted from zero; a folded line has no mark.
    pub line: usize,
    pub glyph: &'static str,
    pub color: Color32,
    pub tooltip: Option<String>,
    pub action: Action,
    /// Draw the glyph on a small rounded button instead of bare.
    pub boxed: bool,
}

/// Lists the marks of one document.
pub(crate) type Provider = fn(&App, &Document) -> Vec<GutterMark>;

/// Everything that puts marks in the gutter.
const PROVIDERS: &[Provider] = &[crate::testing::gutter_marks, crate::http::gutter_marks];

/// The marks of a document from every provider.
pub(crate) fn marks(app: &App, tab: &Document) -> Vec<GutterMark> {
    PROVIDERS
        .iter()
        .flat_map(|provider| provider(app, tab))
        .collect()
}
