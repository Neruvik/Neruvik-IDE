//! A choice of a value, or of a way to show something, from two to four short options side by side.
//!
//! For what one place shows, use [`crate::tabs`]; for more options, a drop-down.

use egui::accesskit::Role as Kind;
use egui::{
    Align2, Color32, FontId, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use crate::button::focus_ring_in;
use crate::pal;
use crate::preferences::widgets::paint_semibold;
use crate::roving::{Arrows, Roving};
use crate::theme::{control, radius, text};

/// Between the frame and the options.
const INSET: f32 = 3.0;
/// At the sides of a text.
const PADDING: f32 = 14.0;
/// Between two options.
const GAP: f32 = 1.0;

/// One of the options of a [`Segmented`] choice.
pub(crate) struct Choice<T> {
    value: T,
    text: String,
    name: Option<String>,
    hint: Option<String>,
    enabled: bool,
}

impl<T> Choice<T> {
    pub(crate) fn new(value: T, text: impl Into<String>) -> Self {
        Self {
            value,
            text: text.into(),
            name: None,
            hint: None,
            enabled: true,
        }
    }

    /// What a screen reader says in place of the text.
    pub(crate) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// A tooltip.
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl<T, S: Into<String>> From<(T, S)> for Choice<T> {
    fn from((value, text): (T, S)) -> Self {
        Self::new(value, text)
    }
}

/// What [`Segmented::draw`] gives back.
pub(crate) struct Drawn {
    /// Something else is chosen than before.
    pub(crate) changed: bool,
    /// The whole group, to say more about it in the accessibility tree.
    pub(crate) group: Id,
    /// The chosen option, which takes the focus.
    pub(crate) chosen: Id,
    pub(crate) rect: Rect,
}

/// Options side by side in one frame, the chosen one filled.
#[must_use = "a choice is only drawn by `show`"]
pub(crate) struct Segmented<T> {
    name: String,
    options: Vec<Choice<T>>,
    /// The options share this width.
    wide: Option<f32>,
}

impl<T: Clone + PartialEq> Segmented<T> {
    /// `name` says to a screen reader what is chosen.
    pub(crate) fn new(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<Choice<T>>>,
    ) -> Self {
        Self {
            name: name.into(),
            options: options.into_iter().map(Into::into).collect(),
            wide: None,
        }
    }

    /// Makes it `width` wide, with options of the same width.
    pub(crate) fn wide(mut self, width: f32) -> Self {
        self.wide = Some(width);
        self
    }

    /// How wide it will be.
    pub(crate) fn width(&self, ui: &Ui) -> f32 {
        self.wide.unwrap_or_else(|| {
            let widths = self.widths(ui);
            widths.iter().sum::<f32>() + self.between()
        })
    }

    /// The room of the frame that the options do not have.
    fn between(&self) -> f32 {
        2.0 * INSET + GAP * (self.options.len() as f32 - 1.0)
    }

    fn widths(&self, ui: &Ui) -> Vec<f32> {
        if let Some(wide) = self.wide {
            let each = (wide - self.between()) / self.options.len() as f32;
            return vec![each; self.options.len()];
        }
        let width = |option: &Choice<T>| {
            let font = FontId::proportional(text::BODY);
            let galley =
                ui.painter()
                    .layout_no_wrap(option.text.clone(), font, Color32::PLACEHOLDER);
            galley.size().x + 2.0 * PADDING
        };
        self.options.iter().map(width).collect()
    }

    /// Draws it, and sets `value` to what was chosen. True when that is something else than before.
    pub(crate) fn show(self, ui: &mut Ui, value: &mut T) -> bool {
        self.draw(ui, value).changed
    }

    /// The same, with what a form needs to add an error or a description.
    pub(crate) fn draw(self, ui: &mut Ui, value: &mut T) -> Drawn {
        let id = ui.scope_id().with(("segmented", &self.name));
        let size = vec2(self.width(ui), control::HEIGHT);
        let (frame, _) = ui.allocate_exact_size(size, Sense::hover());
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter()
            .rect(frame, radius::CONTROL, pal().rail, line, StrokeKind::Inside);
        let widths = self.widths(ui);
        let builder = UiBuilder::new()
            .id_salt(id)
            .max_rect(frame)
            .accessibility_role(Kind::RadioGroup);
        let ui = &mut ui.new_child(builder);
        let group = ui.unique_id();
        let count = self.options.len();
        ui.ctx().accesskit_node_builder(group, |node| {
            node.set_label(self.name.clone());
            node.set_size_of_set(count);
        });
        let chosen = self.options.iter().position(|one| one.value == *value);
        let options = self.options.iter().enumerate();
        let controls: Vec<_> = options
            .map(|(at, one)| (id.with(at), one.enabled))
            .collect();
        let roving = Roving::new(ui, &controls, chosen, Arrows::Any);
        // An arrow chooses right away, as with other radio buttons.
        let mut picked = roving.moved;
        let mut left = frame.left() + INSET;
        for (index, (option, width)) in self.options.iter().zip(widths).enumerate() {
            let size = vec2(width, frame.height() - 2.0 * INSET);
            let rect = Rect::from_min_size(pos2(left, frame.top() + INSET), size);
            left = rect.right() + GAP;
            let place = |ui: &mut Ui| {
                let response = ui.interact(rect, controls[index].0, roving.sense(index));
                paint(ui, &response, option, index, chosen == Some(index));
                response
            };
            let response = if option.enabled {
                place(ui)
            } else {
                ui.add_enabled_ui(false, place).inner
            };
            if response.clicked() {
                picked = Some(index);
            }
            if let Some(hint) = &option.hint {
                response.on_hover_text(hint).on_disabled_hover_text(hint);
            }
        }
        let picked = picked.filter(|picked| Some(*picked) != chosen);
        if let Some(picked) = picked {
            *value = self.options[picked].value.clone();
        }
        Drawn {
            changed: picked.is_some(),
            group,
            chosen: id.with(picked.or(chosen).unwrap_or(0)),
            rect: frame,
        }
    }
}

fn paint<T>(ui: &Ui, response: &Response, option: &Choice<T>, index: usize, chosen: bool) {
    let enabled = ui.is_enabled();
    let name = option.name.as_ref().unwrap_or(&option.text);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, chosen, name));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_position_in_set(index));
    Roving::describe(ui, response);
    let rect = response.rect;
    let font = FontId::proportional(text::BODY);
    let (center, middle) = (rect.center(), Align2::CENTER_CENTER);
    if chosen {
        ui.painter().rect_filled(rect, radius::SMALL, pal().active);
        paint_semibold(ui, center, middle, &option.text, font, pal().active_ink);
    } else {
        let mut ink = pal().muted;
        if response.hovered() {
            ui.painter().rect_filled(rect, radius::SMALL, pal().hover);
            ink = pal().ink;
        }
        ui.painter().text(center, middle, &option.text, font, ink);
    }
    focus_ring_in(ui, response, rect, radius::SMALL);
}

#[cfg(test)]
mod tests;
