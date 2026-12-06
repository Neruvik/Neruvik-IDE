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
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::clone_on_ref_ptr,
    clippy::default_trait_access,
    clippy::if_not_else,
    clippy::items_after_statements,
    clippy::manual_repeat_n,
    clippy::redundant_closure_for_method_calls,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref,
    clippy::type_complexity,
    clippy::unwrap_used,
    reason = "egui's own code, copied verbatim by scripts/vendor-text-edit.sh"
)]
mod upstream {
    pub mod builder;
    pub mod output;
    pub mod state;

    pub use output::TextEditOutput;
    pub use state::TextEditState;
}

use egui::text::CCursorRange;
use egui::{Galley, Response, Ui, Vec2};

pub use upstream::builder::TextEdit;
pub use upstream::state::TextEditState;
pub use upstream::TextEditOutput;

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

    /// Whether the extension's owner keeps the undo history. The text edit then neither
    /// records its own nor handles the undo and redo keys, so it can never put back a
    /// text it remembers from an earlier frame.
    fn owns_history(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Id, Key, Modifiers, RawInput};

    /// An extension that leaves everything to the text edit, with or without the history.
    struct Quiet(bool);

    impl Extension for Quiet {
        fn pointer(&mut self, _: &Ui, _: &Response, _: &Galley, _: Vec2) -> Option<CCursorRange> {
            None
        }

        fn cursors(&self) -> Vec<CCursorRange> {
            Vec::new()
        }

        fn owns_history(&self) -> bool {
            self.0
        }
    }

    fn frame(ctx: &Context, text: &mut String, time: f64, events: Vec<Event>, owns: bool) {
        let input = RawInput {
            time: Some(time),
            modifiers: Modifiers::COMMAND,
            events,
            ..RawInput::default()
        };
        let id = Id::new("text edit under test");
        let mut extension = Quiet(owns);
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ctx.memory_mut(|memory| memory.request_focus(id));
                TextEdit::multiline(&mut *text)
                    .id(id)
                    .extension(&mut extension)
                    .show(ui);
            });
        });
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Types "x", lets it settle, then presses undo and redo.
    fn undo_and_redo(owns: bool) -> (String, String) {
        let ctx = Context::default();
        let mut text = String::new();
        frame(&ctx, &mut text, 1.0, vec![], owns);
        frame(&ctx, &mut text, 2.0, vec![Event::Text("x".into())], owns);
        frame(&ctx, &mut text, 4.0, vec![], owns);
        assert_eq!(text, "x");
        frame(
            &ctx,
            &mut text,
            6.0,
            vec![key(Key::Z, Modifiers::COMMAND)],
            owns,
        );
        let undone = text.clone();
        let redo = Modifiers::COMMAND | Modifiers::SHIFT;
        frame(&ctx, &mut text, 8.0, vec![key(Key::Z, redo)], owns);
        frame(
            &ctx,
            &mut text,
            10.0,
            vec![key(Key::Y, Modifiers::COMMAND)],
            owns,
        );
        (undone, text)
    }

    #[test]
    fn the_text_edit_undoes_by_itself_unless_the_extension_owns_the_history() {
        assert_eq!(undo_and_redo(false), (String::new(), "x".into()));
        // The text edit leaves Z and Y alone: it could only put back what it remembers.
        assert_eq!(undo_and_redo(true), ("x".into(), "x".into()));
    }
}
