// Copied from egui 0.31.1, src/widgets/text_edit/output.rs, by scripts/vendor-text-edit.sh.
// License: ../LICENSE-egui-MIT.
// Do not edit by hand: Neruvik changes live in scripts/text_edit.patch.

use std::sync::Arc;

use egui::text::CursorRange;

/// The output from a [`TextEdit`](egui::TextEdit).
pub struct TextEditOutput {
    /// The interaction response.
    pub response: egui::Response,

    /// How the text was displayed.
    pub galley: Arc<egui::Galley>,

    /// Where the text in [`Self::galley`] ended up on the screen.
    pub galley_pos: egui::Pos2,

    /// The text was clipped to this rectangle when painted.
    pub text_clip_rect: egui::Rect,

    /// The state we stored after the run.
    pub state: super::TextEditState,

    /// Where the text cursor is.
    pub cursor_range: Option<CursorRange>,
}

impl TextEditOutput {
    #[deprecated = "Renamed `self.galley_pos`"]
    pub fn text_draw_pos(&self) -> egui::Pos2 {
        self.galley_pos
    }
}

// TODO(emilk): add `output.paint` and `output.store` and split out that code from `TextEdit::show`.
