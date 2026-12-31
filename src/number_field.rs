//! A field for a number, with a unit and two steps.
//!
//! The number counts at Enter, at a step, or when the focus leaves the field. One outside the
//! range is refused with a message that names the range: nobody gets a number they did not type.

use crate::pal;
use crate::text_field::{TextField, problem};
use crate::theme::{control, field, number, text};
use crate::ui::menu_icons::{self, MenuIcon};
use egui::{
    Event, EventFilter, FontId, Key, Modifiers, Rect, Response, Role, Sense, Stroke, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};
use std::fmt::Display;
use std::ops::{Add, RangeInclusive, Sub};
use std::str::FromStr;

/// How many steps Shift with an arrow takes.
const MANY: usize = 10;

/// What a number has to do to be in a field.
pub(crate) trait Number:
    Copy + PartialOrd + Display + FromStr + Add<Output = Self> + Sub<Output = Self>
{
}

impl<T> Number for T where
    T: Copy + PartialOrd + Display + FromStr + Add<Output = T> + Sub<Output = T>
{
}

/// A number between two others.
#[must_use = "a field is only drawn by `show`"]
pub(crate) struct NumberField<T> {
    name: String,
    range: RangeInclusive<T>,
    step: T,
    decimals: usize,
    unit: String,
    toolbar: bool,
}

/// What is typed in a field and does not count yet.
#[derive(Clone)]
struct Draft {
    text: String,
    /// The number of the field when this was typed. Another one makes the draft old.
    before: String,
    /// It is not a number of the range, and the person was told.
    refused: bool,
}

impl<T: Number> NumberField<T> {
    /// `name` is what a screen reader says. An arrow takes one `step`.
    pub(crate) fn new(name: impl Into<String>, range: RangeInclusive<T>, step: T) -> Self {
        Self {
            name: name.into(),
            range,
            step,
            decimals: 0,
            unit: String::new(),
            toolbar: false,
        }
    }

    /// Digits after the decimal point.
    pub(crate) fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    /// What the number counts, such as `px`.
    pub(crate) fn unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    /// The height of toolbars.
    #[cfg_attr(
        not(feature = "marketplace"),
        expect(dead_code, reason = "only the Marketplace has one in a toolbar")
    )]
    pub(crate) fn toolbar(mut self) -> Self {
        self.toolbar = true;
        self
    }

    fn written(&self, value: T) -> String {
        let digits = self.decimals;
        format!("{value:.digits$}")
    }

    /// The number that is typed, when it is one of the range.
    fn read(&self, text: &str) -> Option<T> {
        let text = text.trim();
        let text = text.strip_suffix(self.unit.as_str()).unwrap_or(text);
        let value = text.trim().replace(',', ".").parse().ok()?;
        self.range.contains(&value).then_some(value)
    }

    /// Takes a step, and stays at the end of the range.
    fn stepped(&self, value: T, up: bool) -> T {
        let (least, most) = (*self.range.start(), *self.range.end());
        if up {
            // Compared this way round, a number without a sign does not go past its ends.
            if value < most && most - value > self.step {
                value + self.step
            } else {
                most
            }
        } else if value > least && value - least > self.step {
            value - self.step
        } else {
            least
        }
    }

    /// Room for the longest number with its unit.
    fn width(&self, ui: &Ui) -> f32 {
        let ends = [self.range.start(), self.range.end()];
        let ends = ends.map(|end| measure(ui, &self.written(*end)));
        let unit = if self.unit.is_empty() {
            0.0
        } else {
            number::UNIT_GAP + measure(ui, &self.unit)
        };
        let content = ends[0].max(ends[1]) + unit + number::FREE;
        (field::PADDING + content + number::STEPS).ceil()
    }

    /// Draws it. True when `value` is another one than before.
    pub(crate) fn show(self, ui: &mut Ui, value: &mut T) -> bool {
        let id = ui.scope_id().with(("number-field", &self.name));
        let before = self.written(*value);
        let kept = ui.data(|data| data.get_temp::<Draft>(id));
        let mut draft = kept
            .filter(|draft| draft.before == before)
            .unwrap_or_else(|| Draft {
                text: before.clone(),
                before: before.clone(),
                refused: false,
            });
        let steps = if ui.is_enabled() && ui.memory(|memory| memory.has_focus(id)) {
            keys(ui)
        } else {
            0
        };

        let width = self.width(ui);
        let edit = TextField::new(&mut draft.text)
            .id(id)
            .name(&self.name)
            .width(width)
            .end(number::STEPS)
            .invalid(draft.refused);
        let edit = if self.toolbar { edit.toolbar() } else { edit };
        let response = ui.add(edit);
        if response.has_focus() {
            // Up and down are steps here, and do not move the focus.
            let filter = EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
        }
        if response.changed() {
            draft.refused = false;
        }
        self.paint_unit(ui, &response, &draft.text);
        let steps = steps + self.buttons(ui, &response);

        let mut picked = None;
        if steps != 0 {
            let from = self.read(&draft.text).unwrap_or(*value);
            let to = (0..steps.unsigned_abs()).fold(from, |at, _| self.stepped(at, steps > 0));
            picked = Some(to);
        } else if response.lost_focus() {
            if escaped(ui) {
                draft.text.clone_from(&before);
                draft.refused = false;
            } else if draft.text != before {
                picked = self.read(&draft.text);
                draft.refused = picked.is_none();
            }
        }
        if let Some(picked) = picked {
            *value = picked;
            draft = Draft {
                text: self.written(picked),
                before: self.written(picked),
                refused: false,
            };
        }
        let changed = draft.before != before;
        let range = t!(
            "number.range",
            from = self.written(*self.range.start()),
            to = self.written(*self.range.end())
        );
        if draft.refused {
            if ui.layout().is_horizontal() {
                refuse_beside(ui, &response, &range);
            } else {
                problem(ui, &response, &range);
            }
        } else {
            ui.ctx()
                .accesskit_node_builder(id, |node| node.set_description(&*range));
        }
        ui.data_mut(|data| data.insert_temp(id, draft));
        changed
    }

    fn paint_unit(&self, ui: &Ui, response: &Response, typed: &str) {
        let rect = response.rect;
        let left = rect.left() + field::PADDING + measure(ui, typed) + number::UNIT_GAP;
        let room = rect.right() - number::STEPS - left;
        if self.unit.is_empty() || measure(ui, &self.unit) > room {
            return;
        }
        ui.painter().text(
            pos2(left, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &self.unit,
            FontId::proportional(text::BODY),
            pal().muted,
        );
    }

    /// The two steps at the end of the field, which Tab passes by: the arrows do the same.
    fn buttons(&self, ui: &mut Ui, response: &Response) -> isize {
        let area = response.rect.shrink(1.0);
        let left = area.right() - number::STEPS;
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().vline(left, area.y_range(), line);
        let (_, area) = area.split_left_right_at_x(left);
        let (upper, lower) = area.split_top_bottom_at_y(area.center().y);
        let mut steps = 0;
        for (rect, icon, name, step) in [
            (upper, MenuIcon::ChevronUp, t!("number.more"), 1),
            (lower, MenuIcon::ChevronDown, t!("number.less"), -1),
        ] {
            let button = ui.interact(rect, response.id.with(step), Sense::CLICK);
            let name = format!("{}: {name}", self.name);
            button.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
            let ink = if button.hovered() {
                pal().ink
            } else {
                pal().muted
            };
            // A little closer to each other than the middles of the halves.
            let closer = if step > 0 { 1.0 } else { -1.0 };
            let middle = rect.center() + vec2(0.0, closer);
            let square = Rect::from_center_size(middle, Vec2::splat(number::CHEVRON));
            menu_icons::paint(ui, square, icon, ink);
            if button.clicked() {
                steps += step;
            }
        }
        steps
    }
}

/// Says the range in the row of the field, in one line with it.
fn refuse_beside(ui: &mut Ui, field: &Response, range: &str) {
    ui.ctx()
        .accesskit_node_builder(field.id, |node| node.set_description(range));
    let font = FontId::proportional(text::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(range.to_owned(), font, pal().error);
    let lead = control::ICON + field::PROBLEM_GAP;
    let size = vec2(lead + galley.size().x, field.rect.height());
    let (rect, said) = ui.allocate_exact_size(size, Sense::hover());
    said.widget_info(|| WidgetInfo::labeled(Role::Label, true, range));
    let middle = pos2(rect.left() + control::ICON / 2.0, rect.center().y);
    let icon = Rect::from_center_size(middle, Vec2::splat(control::ICON));
    menu_icons::paint(ui, icon, MenuIcon::CircleX, pal().error);
    let place = pos2(rect.left() + lead, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(place, galley, pal().error);
}

/// The steps that the arrows take in this frame.
fn keys(ui: &Ui) -> isize {
    ui.input_mut(|input| {
        let mut steps = 0;
        for (key, step) in [(Key::ArrowUp, 1), (Key::ArrowDown, -1)] {
            for _ in 0..input.count_and_consume_key(Modifiers::SHIFT, key) {
                steps += step * MANY.cast_signed();
            }
            for _ in 0..input.count_and_consume_key(Modifiers::NONE, key) {
                steps += step;
            }
        }
        steps
    })
}

/// Whether Escape took the focus. The app can have taken the key itself by now.
fn escaped(ui: &Ui) -> bool {
    ui.input(|input| {
        input.raw.events.iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    ..
                }
            )
        })
    })
}

fn measure(ui: &Ui, content: &str) -> f32 {
    let font = FontId::proportional(text::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap(content.to_owned(), font, pal().ink);
    galley.size().x
}

#[cfg(test)]
mod tests;
