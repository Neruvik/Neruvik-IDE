//! A slider, for a value whose effect is seen at once.
//!
//! It always stands beside a [`crate::number_field`] for the exact value.

use crate::pal;
use crate::theme::{control, slider as size};
use egui::accesskit::Action;
use egui::{EventFilter, Key, Modifiers, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use std::ops::RangeInclusive;

/// A whole number on a line between two others. True when it changed. `name` is what a screen
/// reader says.
pub(crate) fn slider(ui: &mut Ui, name: &str, value: &mut f32, range: RangeInclusive<f32>) -> bool {
    let (least, most) = (*range.start(), *range.end());
    let (rect, response) =
        ui.allocate_exact_size(vec2(size::WIDTH, size::HEIGHT), Sense::click_and_drag());
    let track = Rect::from_center_size(
        rect.center(),
        vec2(size::WIDTH - 2.0 * size::KNOB, size::TRACK),
    );
    let mut next = *value;
    if let Some(pointer) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        response.request_focus();
        let part = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
        next = least + part * (most - least);
    }
    if response.has_focus() && ui.is_enabled() {
        let filter = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
        next = keys(ui, next, least, most);
    }
    let asked = |action| ui.input(|input| input.num_accesskit_action_requests(response.id, action));
    next += asked(Action::Increment) as f32 - asked(Action::Decrement) as f32;
    let next = next.round().clamp(least, most);
    let changed = (next - *value).abs() > f32::EPSILON;
    *value = next;

    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::slider(enabled, f64::from(next), name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_min_numeric_value(f64::from(least));
        node.set_max_numeric_value(f64::from(most));
        node.set_numeric_value_step(1.0);
        if enabled {
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
        }
    });
    let part = (next - least) / (most - least);
    let knob = pos2(track.left() + part * track.width(), rect.center().y);
    let done = track.with_max_x(knob.x);
    let round = size::TRACK / 2.0;
    ui.painter().rect_filled(track, round, pal().line);
    ui.painter().rect_filled(done, round, pal().accent);
    if response.hovered() || response.dragged() {
        let halo = pal().accent.gamma_multiply(0.18);
        ui.painter()
            .circle_filled(knob, size::KNOB + control::RING, halo);
    }
    ui.painter().circle_filled(knob, size::KNOB, pal().accent);
    if response.has_focus() {
        let ring = Stroke::new(control::RING, pal().accent);
        let radius = size::KNOB + control::RING_GAP + control::RING / 2.0;
        ui.painter().circle_stroke(knob, radius, ring);
    }
    changed
}

fn keys(ui: &Ui, mut value: f32, least: f32, most: f32) -> f32 {
    ui.input_mut(|input| {
        for (key, step) in [
            (Key::ArrowRight, 1.0),
            (Key::ArrowUp, 1.0),
            (Key::ArrowLeft, -1.0),
            (Key::ArrowDown, -1.0),
        ] {
            value += input.count_and_consume_key(Modifiers::NONE, key) as f32 * step;
        }
        if input.consume_key(Modifiers::NONE, Key::Home) {
            value = least;
        }
        if input.consume_key(Modifiers::NONE, Key::End) {
            value = most;
        }
    });
    value
}

#[cfg(test)]
mod tests;
