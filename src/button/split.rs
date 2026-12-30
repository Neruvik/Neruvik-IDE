//! A button with a menu joined to it, for other ways to do the same.

use egui::{Color32, CornerRadius, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2};
use egui::{WidgetInfo, pos2, vec2};

use super::{Kind, Look, Size, Touch, focus_ring};
use crate::menu;
use crate::theme::{control, menu as size, radius};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::ui::parts;

/// The part that opens the menu.
const ARROW: f32 = 32.0;
/// Between the edges of the button and the line that divides it.
const DIVIDER: f32 = 6.0;

/// The main action of a place, and beside it a menu with other ways to do it. They are two stops
/// of Tab.
#[must_use = "a button is only drawn by `show`"]
pub(crate) struct SplitButton {
    label: String,
    more: String,
    icon: Option<MenuIcon>,
    enabled: bool,
}

impl SplitButton {
    /// `more` is what the part with the arrow is called.
    pub(crate) fn primary(label: impl Into<String>, more: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            more: more.into(),
            icon: None,
            enabled: true,
        }
    }

    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Whether the action can be done now. The menu stays, since its entries can be off one by one.
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Draws it as wide as there is room, with the menu while that is open. Gives the response of
    /// the action.
    pub(crate) fn show(self, ui: &mut Ui, entries: impl FnOnce(&mut Ui)) -> Response {
        let whole = vec2(ui.available_width(), Size::Normal.height());
        let (rect, _) = ui.allocate_exact_size(whole, Sense::hover());
        let (left, right) = rect.split_left_right_at_x(rect.right() - ARROW);
        let id = ui.scope_id().with(("split-button", &self.more));
        let arrow = ui.interact(right, id.with("more"), Sense::click());
        arrow.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &self.more));
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&arrow));
        ui.ctx().accesskit_node_builder(arrow.id, |node| {
            node.set_has_popup(egui::accesskit::HasPopup::Menu);
            node.set_expanded(open);
        });

        let look = |touch| Kind::Primary.look(touch);
        let ink = look(Touch::None).ink;
        let half = |ui: &Ui, rect: Rect, look: Look, corners: CornerRadius| {
            let none = Stroke::NONE;
            ui.painter()
                .rect(rect, corners, look.fill, none, StrokeKind::Inside);
        };
        let round = radius::CONTROL;
        let touch = if open {
            Touch::Pressed
        } else {
            Touch::of(&arrow)
        };
        let corners = CornerRadius {
            ne: round,
            se: round,
            ..CornerRadius::ZERO
        };
        half(ui, right, look(touch), corners);
        let icon = if open {
            MenuIcon::ChevronUp
        } else {
            MenuIcon::ChevronDown
        };
        let square = Rect::from_center_size(right.center(), Vec2::splat(size::ARROW));
        menu_icons::paint(ui, square, icon, ink);

        // The fill stays when the action is off, or the halves would look like two buttons.
        let action = ui.add_enabled(self.enabled, |ui: &mut Ui| {
            ui.interact(left, id, Sense::click())
        });
        let enabled = self.enabled && ui.is_enabled();
        action.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &self.label));
        let corners = CornerRadius {
            nw: round,
            sw: round,
            ..CornerRadius::ZERO
        };
        half(ui, left, look(Touch::of(&action)), corners);
        let ink_of_action = if self.enabled {
            ink
        } else {
            ink.gamma_multiply(control::DISABLED)
        };
        let cut = self.paint_label(ui, left, ink_of_action);
        ui.painter().vline(
            right.left(),
            rect.y_range().shrink(DIVIDER),
            Stroke::new(1.0_f32, ink.gamma_multiply(0.35)),
        );
        focus_ring(ui, &action, round);
        focus_ring(ui, &arrow, round);
        menu::below(&arrow).show(entries);
        arrow.on_hover_text(&self.more);
        if cut {
            return action
                .on_hover_text(&self.label)
                .on_disabled_hover_text(&self.label);
        }
        action
    }

    /// The icon and the label in the middle of `rect`. True when there was no room for the label.
    fn paint_label(&self, ui: &Ui, rect: Rect, ink: Color32) -> bool {
        let lead = self.icon.map_or(0.0, |_| control::ICON + control::ICON_GAP);
        let font = egui::FontId::proportional(Size::Normal.text());
        let format = egui::TextFormat::simple(font, ink);
        let room = rect.width() - lead - 2.0 * Size::Normal.padding();
        let label = parts::text(ui, &self.label, format, room);
        let start = rect.center().x - f32::midpoint(lead, label.size().x);
        if let Some(icon) = self.icon {
            let middle = pos2(start + control::ICON / 2.0, rect.center().y);
            let square = Rect::from_center_size(middle, Vec2::splat(control::ICON));
            menu_icons::paint(ui, square, icon, ink);
        }
        parts::paint_text(ui, &label, start + lead, rect.center().y);
        label.elided
    }
}
