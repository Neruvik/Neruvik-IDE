//! The button of an action, such as Save or Cancel: one shape, font and padding wherever it is.
//!
//! The dialogs use it. New buttons should too, instead of an [`egui::Button`] with a size and
//! colors of its own; the measures are in [`crate::theme::control`].

use egui::{Atom, FontId, IntoAtoms as _, Response, RichText, Stroke, Ui, Vec2, Widget, vec2};

use crate::pal;
use crate::theme::{self, control};
use crate::ui::menu_icons::{self, MenuIcon};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    Danger,
}

/// A button with a label and, if set, an icon before it.
#[must_use = "a button is only shown when it is added to a `Ui`"]
pub(crate) struct ActionButton {
    label: String,
    kind: Kind,
    icon: Option<MenuIcon>,
    enabled: bool,
}

impl ActionButton {
    fn new(kind: Kind, label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind,
            icon: None,
            enabled: true,
        }
    }

    /// The main action, at most one in a place.
    pub(crate) fn primary(label: impl Into<String>) -> Self {
        Self::new(Kind::Primary, label)
    }

    /// Any other action, such as Cancel.
    pub(crate) fn secondary(label: impl Into<String>) -> Self {
        Self::new(Kind::Secondary, label)
    }

    /// The action that destroys something.
    pub(crate) fn danger(label: impl Into<String>) -> Self {
        Self::new(Kind::Danger, label)
    }

    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Widget for ActionButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let response = ui
            .add_enabled_ui(self.enabled, |ui| {
                // What is around the button, such as a tight list, does not change its shape.
                let spacing = ui.spacing_mut();
                spacing.button_padding = vec2(control::ACTION_PADDING, control::PADDING_Y);
                spacing.interact_size.y = control::HEIGHT;
                spacing.icon_spacing = control::ICON_GAP;
                let label = RichText::new(self.label).font(FontId::proportional(control::TEXT));
                let atoms = match self.icon {
                    Some(icon) => {
                        let size = Vec2::splat(control::ICON);
                        let icon = Atom::paint(size, move |ui, args| {
                            menu_icons::paint(ui, args.rect, icon, args.fallback_text_color);
                        });
                        (icon, label).into_atoms()
                    }
                    None => label.into_atoms(),
                };
                let button = egui::Button::new(atoms).corner_radius(control::RADIUS);
                match self.kind {
                    Kind::Primary => ui.add(theme::primary(button)),
                    Kind::Secondary => ui.add(button),
                    Kind::Danger => ui.add(theme::danger(button)),
                }
            })
            .inner;
        // Enter presses the button with the focus, so it has to stand out.
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.expand(2.0),
                control::RADIUS + 2,
                Stroke::new(2.0_f32, pal().accent_line),
                egui::StrokeKind::Outside,
            );
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};

    fn buttons() -> [ActionButton; 5] {
        [
            ActionButton::primary("Same"),
            ActionButton::secondary("Same"),
            ActionButton::danger("Same"),
            ActionButton::primary("Same").enabled(false),
            ActionButton::secondary("Same").icon(MenuIcon::X),
        ]
    }

    #[test]
    fn every_kind_has_the_same_shape_whatever_is_around_it() {
        let mut harness = Harness::new_ui(|ui| {
            theme::apply(ui.ctx(), "material");
            for button in buttons() {
                ui.add(button);
            }
            ui.spacing_mut().button_padding = vec2(1.0, 0.0);
            ui.spacing_mut().interact_size.y = 16.0;
            for button in buttons() {
                ui.add(button);
            }
        });
        harness.run();
        let sizes: Vec<_> = harness
            .get_all_by_label("Same")
            .map(|node| node.rect().size())
            .collect();
        assert_eq!(sizes.len(), 10);
        for row in sizes.chunks(5) {
            let plain = row[0];
            assert_eq!(plain.y, control::HEIGHT);
            assert!(row[..4].iter().all(|size| *size == plain), "{row:?}");
            let with_icon = plain + vec2(control::ICON + control::ICON_GAP, 0.0);
            assert!((row[4] - with_icon).length() < 0.5, "{row:?}");
        }
        assert_eq!(sizes[..5], sizes[5..]);
    }
}
