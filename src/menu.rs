//! The entries of a menu: context menus, and the menus of buttons and fields.
//!
//! The menus of the title bar have rows of their own, in `ui/menu_list.rs`.

use egui::{Button, InnerResponse, IntoAtoms, Response, Ui};

/// An entry that does something.
pub(crate) fn item<'a>(ui: &mut Ui, text: impl IntoAtoms<'a>) -> Response {
    ui.add(entry(text))
}

/// Like [`item`]. It is always there, but cannot always be chosen.
pub(crate) fn item_if<'a>(ui: &mut Ui, enabled: bool, text: impl IntoAtoms<'a>) -> Response {
    ui.add_enabled(enabled, entry(text))
}

/// An entry to add to, such as a shortcut at its end.
#[expect(clippy::disallowed_methods, reason = "this is the shared entry")]
pub(crate) fn entry<'a>(text: impl IntoAtoms<'a>) -> Button<'a> {
    Button::new(text)
}

/// One of several names, of which the current one is marked.
#[expect(clippy::disallowed_methods, reason = "this is the shared entry")]
pub(crate) fn choice<'a>(ui: &mut Ui, current: bool, text: impl IntoAtoms<'a>) -> Response {
    ui.selectable_label(current, text)
}

/// One of a few options of a setting.
#[expect(
    clippy::disallowed_methods,
    reason = "the design has no radio button yet"
)]
pub(crate) fn radio<'a>(ui: &mut Ui, on: bool, text: impl IntoAtoms<'a>) -> Response {
    ui.radio(on, text)
}

/// An entry that opens a menu beside it.
#[expect(clippy::disallowed_methods, reason = "this is the shared entry")]
pub(crate) fn submenu<'a, R>(
    ui: &mut Ui,
    text: impl IntoAtoms<'a>,
    entries: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<Option<R>> {
    ui.menu_button(text, entries)
}
