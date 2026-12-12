//! The editor's text widget: egui's `TextEdit` with hooks for extra carets.
//!
//! `upstream/` is egui's own code, copied by `scripts/vendor-text-edit.sh` with the
//! changes in `scripts/text_edit.patch`. Keep those changes to small hook calls and
//! put Neruvik's logic here or in `crate::carets`, so updating egui stays a matter of
//! rerunning the script.
//!
//! egui is © Emil Ernerfeldt and contributors, under the MIT or Apache-2.0 license
//! (<https://github.com/emilk/egui>).

#[rustfmt::skip]
#[expect(
    dead_code,
    clippy::allow_attributes_without_reason,
    clippy::cast_possible_truncation,
    clippy::redundant_clone,
    clippy::default_trait_access,
    clippy::cast_lossless,
    clippy::needless_range_loop,
    clippy::items_after_statements,
    clippy::redundant_closure_for_method_calls,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref,
    reason = "egui's own code, copied verbatim by scripts/vendor-text-edit.sh"
)]
mod upstream {
    pub mod builder;
    pub mod output;
    pub mod state;
    pub mod visuals;

    pub use output::TextEditOutput;
    pub use state::TextEditState;
}

use egui::text::CCursorRange;
use egui::{Galley, Response, Ui, Vec2};
use std::ops::Range;

pub use upstream::TextEditOutput;
pub use upstream::builder::TextEdit;
pub use upstream::state::TextEditState;

/// Behavior Neruvik adds to the text edit.
pub trait Extension {
    /// Called on pointer interaction before the default selection handling.
    /// `pos` is relative to the galley. Returning a range takes over the gesture:
    /// it becomes the primary cursor and the default handling is skipped.
    fn pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        galley: &Galley,
        pos: Vec2,
    ) -> Option<CCursorRange>;

    /// Cursors besides the primary one, painted with the same selection and blink.
    fn cursors(&self) -> Vec<CCursorRange>;

    /// What Enter inserts in place of the selected character range.
    fn line_break(&self, text: &str, selection: Range<usize>) -> LineBreak;
}

/// What Enter inserts, and after how many of its characters the caret goes.
#[derive(Debug)]
pub struct LineBreak {
    pub text: String,
    pub caret: usize,
    /// How many characters before the caret `text` stands in for.
    pub replaced: usize,
}

/// Copy the leading whitespace before the caret, including on whitespace-only lines.
pub(crate) fn indented_newline(line_prefix: impl Iterator<Item = char>) -> String {
    std::iter::once('\n')
        .chain(line_prefix.take_while(|character| matches!(character, ' ' | '\t')))
        .collect()
}
