//! A checkbox for an option of a form, and a switch for a setting that takes effect at once.

use egui::{
    Id, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, TextStyle, Ui, Vec2, Widget,
    WidgetInfo, WidgetText, pos2, vec2,
};

use crate::button::focus_ring;
use crate::pal;
use crate::theme::{checkbox, control, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

/// A box with a tick, and a text beside it that belongs to it.
#[must_use = "a checkbox is only drawn when it is added to a `Ui`"]
pub(crate) struct Checkbox<'a> {
    on: &'a mut bool,
    text: String,
    name: Option<String>,
}

impl<'a> Checkbox<'a> {
    pub(crate) fn new(on: &'a mut bool, text: impl Into<String>) -> Self {
        Self {
            on,
            text: text.into(),
            name: None,
        }
    }

    /// Only the box, beside something that says what it is about. A screen reader says `name`.
    pub(crate) fn without_text(on: &'a mut bool, name: impl Into<String>) -> Self {
        Self {
            on,
            text: String::new(),
            name: Some(name.into()),
        }
    }
}

impl Widget for Checkbox<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let galley = (!self.text.is_empty()).then(|| {
            let room = ui.available_width() - checkbox::TEXT;
            let text = WidgetText::from(egui::RichText::new(&self.text).size(text::BODY));
            text.into_galley(ui, None, room.max(0.0), TextStyle::Body)
        });
        // A row of the layout it is in, with the box beside the first line of a longer text.
        let row = ui.spacing().interact_size.y.max(checkbox::HEIGHT);
        let line = |text: &egui::Galley| text.rows.first().map_or(0.0, |row| row.height());
        let size = galley.as_ref().map_or(vec2(checkbox::BOX, row), |text| {
            let more = text.size().y - line(text);
            vec2(checkbox::TEXT + text.size().x, row + more)
        });
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *self.on = !*self.on;
            response.mark_changed();
        }
        let center = rect.min + vec2(checkbox::BOX, row) / 2.0;
        let name = self.name.as_ref().unwrap_or(&self.text);
        show(ui, &response, center, (*self.on, ui.is_enabled()), name);
        if let Some(text) = galley {
            let at = pos2(rect.left() + checkbox::TEXT, center.y - line(&text) / 2.0);
            ui.painter().galley(at, text, pal().ink);
        }
        response
    }
}

/// The box of a row that is laid out by hand. Its middle is at `center`, and it takes the clicks
/// in `area`. The caller changes what it shows, and ignores a click while it is not enabled: the
/// box looks the same then, for what is only busy for a moment.
pub(crate) fn box_at(
    ui: &Ui,
    (id, area): (Id, Rect),
    center: Pos2,
    (on, enabled): (bool, bool),
    name: &str,
) -> Response {
    let response = ui.interact(area, id, Sense::click());
    show(ui, &response, center, (on, enabled), name);
    response
}

fn show(ui: &Ui, response: &Response, center: Pos2, (on, enabled): (bool, bool), name: &str) {
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, on, name));
    let rect = Rect::from_center_size(center, Vec2::splat(checkbox::BOX));
    if !ui.is_rect_visible(rect) {
        return;
    }
    if on {
        ui.painter()
            .rect_filled(rect, radius::CHECKBOX, pal().accent);
        let tick = rect.shrink(checkbox::TICK);
        menu_icons::paint(ui, tick, MenuIcon::Check, pal().on_accent);
    } else {
        let line = if response.hovered() && enabled {
            pal().accent_line
        } else {
            pal().muted
        };
        let line = Stroke::new(1.0_f32, line);
        ui.painter()
            .rect(rect, radius::CHECKBOX, pal().card, line, StrokeKind::Inside);
    }
    // Around the box and not around the text.
    let boxed = Response {
        rect,
        ..response.clone()
    };
    focus_ring(ui, &boxed, radius::CHECKBOX);
}

/// A switch without a text: `name` is what the row beside it says, for a screen reader.
pub(crate) fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(checkbox::SWITCH, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, *on, name));
    let (track, knob, x) = if *on {
        (pal().accent, pal().on_accent, rect.right() - 11.0)
    } else {
        (pal().muted, pal().card, rect.left() + 11.0)
    };
    ui.painter()
        .rect_filled(rect, checkbox::SWITCH_RADIUS, track);
    let knob_at = pos2(x, rect.center().y);
    ui.painter()
        .circle_filled(knob_at, control::ICON / 2.0, knob);
    focus_ring(ui, &response, checkbox::SWITCH_RADIUS);
    response
}

#[cfg(test)]
mod tests;
