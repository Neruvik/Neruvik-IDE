//! What the pages of a review share: who wrote something, and the text of a comment.

use super::{Act, Scene};
use crate::preview::{Answer, Around, Pressed};
use crate::theme::text;
use crate::ui::parts::{paint_text, text as one_line};
use crate::{RichText, Ui, pal};
use egui::{Color32, Sense, pos2, vec2};
use std::collections::HashMap;

pub(super) const AVATAR: f32 = 20.0;

/// The first letter of a person on a circle, always in the same color.
pub(super) fn avatar(ui: &mut Ui, name: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(AVATAR, AVATAR), Sense::hover());
    let palette = pal();
    let colors = [
        palette.purple,
        palette.green,
        palette.blue,
        palette.accent,
        palette.amber,
    ];
    let sum = name.bytes().fold(7_u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    let color = colors[sum as usize % colors.len()];
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 48);
    ui.painter()
        .circle_filled(rect.center(), AVATAR / 2.0, fill);
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, color);
    let letter = one_line(ui, &letter, format, AVATAR);
    let left = rect.center().x - letter.size().x / 2.0;
    paint_text(ui, &letter, left, rect.center().y);
}

/// A name that stands out from the text beside it.
pub(super) fn strong(ui: &mut Ui, content: &str) {
    let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
    let galley = one_line(ui, content, format, ui.available_width());
    ui.add(egui::Label::new(galley));
}

pub(super) fn muted(content: impl Into<String>) -> RichText {
    RichText::new(content).size(text::SMALL).color(pal().muted)
}

/// Who wrote it and when. What `beside` adds is at the right.
pub(super) fn byline(ui: &mut Ui, name: &str, when: &str, beside: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        avatar(ui, name);
        strong(ui, name);
        if !when.is_empty() {
            ui.label(muted(when));
        }
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, beside);
    });
}

/// Draws `contents` where the text of a comment begins: below the name, not below the avatar.
pub(super) fn indented<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let left = AVATAR + 8.0;
    let top = ui.cursor().min;
    let room = egui::Rect::from_min_max(pos2(top.x + left, top.y), ui.max_rect().max);
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(room));
    let result = contents(&mut inner);
    let used = inner.min_rect();
    ui.allocate_rect(used, Sense::hover());
    result
}

/// The text of a comment, which is Markdown.
pub(super) fn body(
    ui: &mut Ui,
    scene: &mut Scene<'_>,
    bodies: &mut HashMap<String, Answer>,
    (key, source): (String, &str),
) {
    let around = Around {
        syntax: scene.syntax,
        theme: scene.theme,
        root: scene.root,
        files: scene.files,
        insert: false,
    };
    let answer = bodies.entry(key).or_default();
    if let Some(Pressed::Open(place)) = answer.show(ui, scene.cache, source, &around) {
        scene.acts.push(Act::Place(place));
    }
}
