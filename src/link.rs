//! A text that leads somewhere: to a file, another view, or a page on the web.
//!
//! What changes something is a button, see [`crate::button`].

use crate::button::focus_ring_in;
use crate::pal;
use crate::theme::{radius, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::ui::parts;
use egui::{
    CursorIcon, FontId, OpenUrl, Rect, Response, Role, Sense, Stroke, Ui, Vec2, Widget, WidgetInfo,
    pos2, vec2,
};

/// The square of the icon of a page on the web, and the room before it.
const ICON: f32 = 12.0;
const ICON_GAP: f32 = 5.0;

/// A link in the color of the accent, underlined under the pointer and with the focus.
#[must_use = "a link is only shown when it is added to a `Ui`"]
pub(crate) struct Link {
    label: String,
    font: FontId,
    url: Option<String>,
}

impl Link {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            font: FontId::proportional(text::BODY),
            url: None,
        }
    }

    /// Opens this address in the browser, which an icon says.
    pub(crate) fn web(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            url: Some(url.into()),
            ..Self::new(label)
        }
    }

    /// The label is a path or another piece of code.
    pub(crate) fn code(mut self) -> Self {
        self.font = FontId::monospace(text::SMALL);
        self
    }
}

impl Widget for Link {
    fn ui(self, ui: &mut Ui) -> Response {
        let ink = pal().accent;
        let end = self.url.as_ref().map_or(0.0, |_| ICON + ICON_GAP);
        let format = egui::TextFormat::simple(self.font, ink);
        // At the right end of a row, `available_width` is what is left there.
        let room = ui.available_width() - end;
        let label = parts::text(ui, &self.label, format, room);
        let size = vec2(label.size().x + end, label.size().y);
        let (_, response) = ui.allocate_at_least(size, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), &self.label));
        let rect = Rect::from_center_size(response.rect.center(), size);
        parts::paint_text(ui, &label, rect.left(), rect.center().y);
        if response.hovered() || response.has_focus() {
            let under = rect.left()..=rect.left() + label.size().x;
            let line = Stroke::new(1.0_f32, ink);
            ui.painter().hline(under, rect.bottom() - 0.5, line);
        }
        if self.url.is_some() {
            let middle = pos2(rect.right() - ICON / 2.0, rect.center().y);
            let square = Rect::from_center_size(middle, Vec2::splat(ICON));
            menu_icons::paint(ui, square, MenuIcon::OpenElsewhere, ink);
        }
        focus_ring_in(
            ui,
            &response,
            rect.expand2(vec2(4.0, 2.0)),
            radius::CHECKBOX,
        );
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if let Some(url) = self.url {
            if response.clicked() {
                ui.open_url(OpenUrl::new_tab(&url));
            }
            return response.on_hover_text(url);
        }
        if label.elided {
            return response.on_hover_text(self.label);
        }
        response
    }
}

#[cfg(test)]
mod tests;
