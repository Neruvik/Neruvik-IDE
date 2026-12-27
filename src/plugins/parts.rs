//! The pieces of the page with plugins: a list on the left, and the details of the chosen item
//! on the right.

use crate::chrome::cut_text;
use crate::preferences::widgets::{Hint, button, hint_row, paint_semibold, toggle};
use crate::runs::card::{badge, group_caption, primary};
use crate::{Color32, FontId, Frame, RichText, Ui, pal};
use egui::{Align, Align2, Layout, Rect, Role, Sense, UiBuilder, WidgetInfo, pos2, vec2};

const LIST: f32 = 320.0;
const GAP: f32 = 16.0;
/// Below this width the details go under the list.
const NARROW: f32 = 700.0;
const ROW: f32 = 44.0;
/// The height of the line under a list.
const FOOTER: f32 = 44.0;

/// The switch of a plugin in the list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    On,
    Off,
    /// On, and it cannot be turned off.
    Locked,
    /// Off, because it does not work on this system.
    Unavailable,
}

impl Switch {
    pub(crate) fn of(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }

    /// Draws it. The new state when the person changed it.
    pub(crate) fn show(self, ui: &mut Ui, label: &str) -> Option<bool> {
        let mut on = matches!(self, Self::On | Self::Locked);
        let free = matches!(self, Self::On | Self::Off);
        ui.add_enabled_ui(free, |ui| toggle(ui, &mut on, label).changed())
            .inner
            .then_some(on)
    }
}

/// How the second line of a row looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Quiet,
    /// Something new, such as an update.
    #[cfg(feature = "marketplace")]
    News,
    /// It waits for the person.
    #[cfg(feature = "marketplace")]
    Asks,
    Wrong,
}

impl Tone {
    fn ink(self, chosen: bool) -> Color32 {
        match self {
            Self::Quiet if chosen => pal().active_ink,
            Self::Quiet => pal().muted,
            #[cfg(feature = "marketplace")]
            Self::News if chosen => pal().active_ink,
            #[cfg(feature = "marketplace")]
            Self::News => pal().accent,
            #[cfg(feature = "marketplace")]
            Self::Asks => pal().amber,
            Self::Wrong => pal().error,
        }
    }
}

/// A row of a list. The key tells the app what it stands for.
pub(crate) struct Row<K> {
    pub key: K,
    pub name: String,
    pub detail: String,
    pub tone: Tone,
    pub switch: Option<Switch>,
    /// Said on the right of a row without a switch.
    pub note: String,
    /// It cannot be used here.
    pub dim: bool,
}

/// What the person did in a list.
pub(crate) enum Picked<K> {
    Row(K),
    Switch(K, bool),
}

/// The rooms for the list and for the details. Without a room of their own the details follow the
/// list and scroll with the page.
pub(crate) fn panes(ui: &mut Ui, height: f32) -> (Rect, Option<Rect>) {
    let width = ui.available_width();
    if width < NARROW {
        let (list, _) = ui.allocate_exact_size(vec2(width, height * 0.7), Sense::hover());
        ui.add_space(GAP);
        return (list, None);
    }
    let (all, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let list = Rect::from_min_size(all.min, vec2(LIST, height));
    let details = Rect::from_min_max(pos2(list.right() + GAP, all.top()), all.max);
    (list, Some(details))
}

/// Draws the frame of a pane and what is in it.
pub(crate) fn pane<R>(ui: &mut Ui, rect: Rect, id: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let outline = egui::Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .rect(rect, 8.0, pal().rail, outline, egui::StrokeKind::Inside);
    let inner = rect.shrink(1.0);
    let mut ui = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    ui.set_clip_rect(inner.intersect(ui.clip_rect()));
    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
    add(&mut ui)
}

/// The details of an item: they scroll when there are more than the pane holds.
pub(crate) fn details<R>(ui: &mut Ui, rect: Option<Rect>, add: impl FnOnce(&mut Ui) -> R) -> R {
    let Some(rect) = rect else {
        return Frame::new()
            .fill(pal().rail)
            .stroke(egui::Stroke::new(1.0_f32, pal().line))
            .corner_radius(8.0)
            .inner_margin(16.0)
            .show(ui, add)
            .inner;
    };
    pane(ui, rect, "details", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("details")
            .auto_shrink([false, false])
            .show(ui, |ui| Frame::new().inner_margin(16.0).show(ui, add).inner)
            .inner
    })
}

/// The rows of a list, with a place under them that stays.
pub(crate) fn list<K: Clone + PartialEq>(
    ui: &mut Ui,
    groups: &[(String, Vec<Row<K>>)],
    chosen: Option<&K>,
    empty: &str,
    footers: u8,
    footer: impl FnOnce(&mut Ui),
) -> Option<Picked<K>> {
    let reserved = FOOTER * f32::from(footers);
    let mut picked = None;
    egui::ScrollArea::vertical()
        .id_salt("list")
        .auto_shrink([false, false])
        .max_height((ui.available_height() - reserved).max(ROW))
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(egui::Margin::symmetric(8, 8))
                .show(ui, |ui| {
                    if groups.iter().all(|(_, rows)| rows.is_empty()) {
                        ui.add_space(8.0);
                        quiet(ui, empty);
                    }
                    for (index, (title, rows)) in groups.iter().enumerate() {
                        if rows.is_empty() {
                            continue;
                        }
                        ui.push_id(index, |ui| {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(7.0);
                                group_caption(ui, &title.to_uppercase());
                            });
                            ui.add_space(6.0);
                            for row in rows {
                                let selected = chosen == Some(&row.key);
                                picked = row.show(ui, selected).or(picked.take());
                                ui.add_space(2.0);
                            }
                        });
                    }
                });
        });
    footer(ui);
    picked
}

/// One line under a list, with a rule over it.
pub(crate) fn footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOTER), Sense::hover());
    let rule = egui::Stroke::new(1.0_f32, pal().soft_line);
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, rule);
    let mut line = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(15.0, 5.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    add(&mut line);
}

/// Text that acts like a button.
pub(crate) fn link(ui: &mut Ui, text: &str, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        ui.link(RichText::new(text).size(13.0).color(pal().accent))
            .clicked()
    })
    .inner
}

/// Small text in the quiet color.
pub(crate) fn quiet(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(pal().muted)).wrap());
}

/// The letters that stand for a plugin: the first ones of its first two words.
fn letters(name: &str) -> String {
    name.split_whitespace()
        .take(2)
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect()
}

impl<K: Clone> Row<K> {
    fn show(&self, ui: &mut Ui, chosen: bool) -> Option<Picked<K>> {
        let full = vec2(ui.available_width(), ROW);
        let (rect, response) = ui.allocate_exact_size(full, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, &self.name));
        let mut picked = response.clicked().then(|| Picked::Row(self.key.clone()));
        if chosen {
            ui.painter().rect_filled(rect, 6.0, pal().active);
        } else if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 6.0, pal().hover);
        }
        let mut right = rect.right() - 8.0;
        if let Some(switch) = self.switch {
            let place = Rect::from_center_size(
                pos2(rect.right() - 28.0, rect.center().y),
                vec2(40.0, 22.0),
            );
            right = place.left() - 8.0;
            let mut ui = ui.new_child(
                UiBuilder::new()
                    .id_salt(("switch", &self.name))
                    .max_rect(place),
            );
            let label = t!("plugins.switch", name = self.name);
            if let Some(on) = switch.show(&mut ui, &label) {
                picked = Some(Picked::Switch(self.key.clone(), on));
            }
        }
        if !ui.is_rect_visible(rect) {
            return picked;
        }
        let square = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(28.0, 28.0));
        badge(ui, square, &letters(&self.name), chosen);
        let small = FontId::proportional(12.0);
        if !self.note.is_empty() {
            let at = pos2(right, rect.center().y);
            let ink = pal().muted;
            let painter = ui.painter();
            let note = painter.text(at, Align2::RIGHT_CENTER, &self.note, small.clone(), ink);
            right = note.left() - 8.0;
        }
        let left = rect.left() + 46.0;
        let ink = match (chosen, self.dim) {
            (true, _) => pal().active_ink,
            (false, true) => pal().muted,
            (false, false) => pal().ink,
        };
        let font = FontId::proportional(13.0);
        let name = cut_text(ui, &self.name, right - left, font.clone(), ink);
        let at = pos2(left, rect.top() + 14.0);
        if chosen && !name.elided {
            paint_semibold(ui, at, Align2::LEFT_CENTER, &self.name, font, ink);
        } else {
            let at = at - vec2(0.0, name.size().y / 2.0);
            ui.painter().galley(at, name, ink);
        }
        let ink = self.tone.ink(chosen);
        let detail = cut_text(ui, &self.detail, right - left, small, ink);
        let at = pos2(left, rect.top() + 31.0 - detail.size().y / 2.0);
        ui.painter().galley(at, detail, ink);
        picked
    }
}

/// The top of the details.
pub(crate) struct Head<'a> {
    pub name: &'a str,
    pub meta: &'a str,
    pub about: &'a str,
    /// The text of the main button.
    pub button: Option<&'a str>,
}

impl Head<'_> {
    /// True when the button was clicked.
    pub(crate) fn show(&self, ui: &mut Ui) -> bool {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let square = Rect::from_min_size(rect.min, vec2(40.0, 40.0));
        badge(ui, square, &letters(self.name), true);
        let mut right = ui.new_child(
            UiBuilder::new()
                .id_salt("head-button")
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let clicked = self
            .button
            .is_some_and(|text| primary(&mut right, text, true).clicked());
        let edge = if self.button.is_some() {
            right.min_rect().left() - 12.0
        } else {
            rect.right()
        };
        let texts = Rect::from_min_max(rect.min + vec2(52.0, 1.0), pos2(edge, rect.bottom()));
        let mut left = ui.new_child(UiBuilder::new().id_salt("head-text").max_rect(texts));
        left.spacing_mut().item_spacing.y = 3.0;
        let name = RichText::new(self.name).size(16.0).color(pal().ink);
        left.add(egui::Label::new(name).truncate());
        let meta = RichText::new(self.meta).size(12.0).color(pal().muted);
        left.add(egui::Label::new(meta).truncate());
        ui.add_space(12.0);
        if !self.about.is_empty() {
            let about = RichText::new(self.about).size(13.0).color(pal().ink);
            ui.add(egui::Label::new(about).wrap());
            ui.add_space(12.0);
        }
        clicked
    }
}

/// A message in a frame of this color. True when its button was clicked.
pub(crate) fn notice(
    ui: &mut Ui,
    color: Color32,
    title: &str,
    text: &str,
    action: Option<&str>,
) -> bool {
    let clicked = Frame::new()
        .fill(pal().base)
        .stroke(egui::Stroke::new(1.0_f32, color))
        .corner_radius(8.0)
        .inner_margin(egui::Margin {
            left: 32,
            right: 14,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let dot = ui.cursor().min + vec2(-14.0, 8.0);
            crate::runs::card::dot(ui, dot, color);
            let title = RichText::new(title).size(13.0).strong().color(pal().ink);
            ui.add(egui::Label::new(title).wrap());
            if !text.is_empty() {
                ui.add_space(6.0);
                quiet(ui, text);
            }
            action.is_some_and(|action| {
                ui.add_space(12.0);
                primary(ui, action, true).clicked()
            })
        })
        .inner;
    ui.add_space(12.0);
    clicked
}

/// A row with a value on the right that cannot be changed here.
pub(crate) fn value(ui: &mut Ui, label: &str, hint: Option<&str>, value: &str, mono: bool) {
    let most = ui.available_width() * 0.6;
    hint_row(ui, label, hint.map(Hint::quiet), 16.0, |ui| {
        let font = if mono {
            FontId::monospace(12.0)
        } else {
            FontId::proportional(13.0)
        };
        let galley = cut_text(ui, value, most, font, pal().muted);
        let elided = galley.elided;
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, value));
        ui.painter().galley(rect.min, galley, pal().muted);
        if elided {
            response.on_hover_text(value);
        }
    });
}

/// A row with a button on the right. True when it was clicked.
pub(crate) fn action(ui: &mut Ui, label: &str, hint: Hint<'_>, text: &str) -> bool {
    let mut clicked = false;
    hint_row(ui, label, Some(hint), 32.0, |ui| {
        clicked = button(ui, text).clicked();
    });
    clicked
}

/// A row with a button that deletes something.
pub(crate) fn removal(ui: &mut Ui, label: &str, hint: &str, name: &str) -> bool {
    let mut clicked = false;
    hint_row(ui, label, Some(Hint::quiet(hint)), 32.0, |ui| {
        let text = RichText::new(t!("plugins.remove"));
        let text = text.size(13.0).color(pal().error);
        ui.spacing_mut().button_padding = vec2(14.0, 0.0);
        let response = ui.add(egui::Button::new(text).min_size(vec2(0.0, 32.0)));
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_label(name.to_owned()));
        clicked = response.clicked();
    });
    clicked
}

/// The row with the switch of a plugin. The new state when the person changed it.
pub(crate) fn switch_row(ui: &mut Ui, switch: Switch, hint: &str) -> Option<bool> {
    let label = if switch == Switch::Locked {
        t!("plugins.always_on")
    } else {
        t!("plugins.enabled")
    };
    let mut changed = None;
    hint_row(ui, &label, Some(Hint::quiet(hint)), 22.0, |ui| {
        changed = switch.show(ui, &label);
    });
    changed
}
