//! One of a few options that need a sentence each. Short options are [`crate::segmented`]
//! choices, and many are a [`crate::drop_down`].

use crate::button::focus_ring;
use crate::pal;
use crate::roving::{Arrows, Roving};
use crate::theme::{checkbox, text};
use crate::ui::parts;
use egui::accesskit::Role as Kind;
use egui::{
    FontId, Rect, Response, Role, Sense, Stroke, StrokeKind, TextFormat, Ui, UiBuilder, Vec2,
    WidgetInfo, WidgetText, pos2, vec2,
};

/// Between two options.
const GAP: f32 = 8.0;
/// The dot in the circle of the chosen option.
const DOT: f32 = 6.0;

struct Choice<T> {
    value: T,
    label: String,
    about: String,
}

/// Options below each other, of which one is chosen.
#[must_use = "options are only drawn by `show`"]
pub(crate) struct Radio<T> {
    name: String,
    options: Vec<Choice<T>>,
}

impl<T: Clone + PartialEq> Radio<T> {
    /// `name` says to a screen reader what is chosen. It is the title above the options.
    pub(crate) fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            options: Vec::new(),
        }
    }

    /// `about` explains the option below its label.
    pub(crate) fn option(
        mut self,
        value: T,
        label: impl Into<String>,
        about: impl Into<String>,
    ) -> Self {
        self.options.push(Choice {
            value,
            label: label.into(),
            about: about.into(),
        });
        self
    }

    /// Draws them, and sets `value` to what was chosen. True when that is another one.
    pub(crate) fn show(self, ui: &mut Ui, value: &mut T) -> bool {
        let id = ui.scope_id().with(("radio", &self.name));
        let builder = UiBuilder::new()
            .id_salt(id)
            .accessibility_role(Kind::RadioGroup);
        let chosen = self.options.iter().position(|one| one.value == *value);
        let picked = ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing.y = GAP;
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                node.set_label(self.name.clone());
                node.set_size_of_set(self.options.len());
            });
            let controls = (0..self.options.len()).map(|at| (id.with(at), ui.is_enabled()));
            let controls: Vec<_> = controls.collect();
            let roving = Roving::new(ui, &controls, chosen, Arrows::Any);
            // An arrow chooses right away, as with other radio buttons.
            let mut picked = roving.moved;
            for (at, option) in self.options.iter().enumerate() {
                let sense = roving.sense(at);
                let response = draw(ui, option, (controls[at].0, sense), chosen == Some(at));
                ui.ctx()
                    .accesskit_node_builder(response.id, |node| node.set_position_in_set(at));
                Roving::describe(ui, &response);
                if response.clicked() {
                    picked = Some(at);
                }
            }
            picked
        });
        let picked = picked.inner.filter(|picked| Some(*picked) != chosen);
        if let Some(picked) = picked {
            *value = self.options[picked].value.clone();
        }
        picked.is_some()
    }
}

/// The circle, the label and what explains it. All of it takes the click.
fn draw<T>(ui: &mut Ui, option: &Choice<T>, (id, sense): (egui::Id, Sense), on: bool) -> Response {
    let left = checkbox::TEXT;
    let room = (ui.available_width() - left).max(0.0);
    let body = FontId::proportional(text::BODY);
    let label = parts::text(ui, &option.label, TextFormat::simple(body, pal().ink), room);
    let small = FontId::proportional(text::SMALL);
    let about = WidgetText::from(option.about.as_str());
    let about = about.into_galley(ui, Some(egui::TextWrapMode::Wrap), room, small);
    // A short option needs no explanation, and no empty line for it.
    let below = if option.about.is_empty() {
        0.0
    } else {
        about.size().y
    };
    let height = checkbox::HEIGHT + below;
    let width = left + label.size().x.max(about.size().x);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let response = ui.interact(rect, id, sense);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, on, &option.label));
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_description(option.about.as_str()));

    let middle = pos2(
        rect.left() + checkbox::BOX / 2.0,
        rect.top() + checkbox::HEIGHT / 2.0,
    );
    let circle = Rect::from_center_size(middle, Vec2::splat(checkbox::BOX));
    let round = checkbox::BOX / 2.0;
    let (fill, line) = if on {
        (pal().accent, pal().accent)
    } else if response.hovered() {
        (pal().card, pal().accent_line)
    } else {
        (pal().card, pal().muted)
    };
    let line = Stroke::new(1.0_f32, line);
    ui.painter()
        .rect(circle, round, fill, line, StrokeKind::Inside);
    if on {
        ui.painter()
            .circle_filled(middle, DOT / 2.0, pal().on_accent);
    }
    // Around the circle and not around the text.
    let circled = Response {
        rect: circle,
        ..response.clone()
    };
    focus_ring(ui, &circled, 8);
    let text = rect.left() + left;
    parts::paint_text(ui, &label, text, middle.y);
    let below = pos2(text, rect.top() + checkbox::HEIGHT);
    ui.painter().galley(below, about, pal().muted);
    response
}

#[cfg(test)]
mod tests;
