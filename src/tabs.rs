//! Tabs: they switch what one place shows, and exactly one of them is selected.
//!
//! A [`TabStrip`] draws them, and [`panel`] is what they switch. To choose a value or a way to show
//! something, use [`crate::segmented`].

use egui::accesskit::Role as Kind;
use egui::{
    Color32, FontId, Galley, Id, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder, WidgetInfo,
    pos2, vec2,
};
use std::sync::Arc;

use crate::button::focus_ring_in;
use crate::pal;
use crate::preferences::widgets::paint_semibold;
use crate::roving::{Arrows, Roving};
use crate::theme::{radius, tab, text};

/// The number beside a title.
struct Badge {
    text: String,
    problem: bool,
}

/// One tab of a [`TabStrip`].
pub(crate) struct Tab<T> {
    value: T,
    title: String,
    badge: Option<Badge>,
    name: Option<String>,
}

impl<T> Tab<T> {
    pub(crate) fn new(value: T, title: impl Into<String>) -> Self {
        Self {
            value,
            title: title.into(),
            badge: None,
            name: None,
        }
    }

    /// How many things the panel has. Nothing is shown for none.
    pub(crate) fn count(self, count: usize) -> Self {
        if count == 0 {
            self
        } else {
            self.badge(count.to_string(), false)
        }
    }

    /// A short text in place of a number, filled with red when it is about a problem. A screen
    /// reader only says the text, so give a [`Tab::name`] that says what the problem is.
    pub(crate) fn badge(mut self, text: impl Into<String>, problem: bool) -> Self {
        let text = text.into();
        self.badge = Some(Badge { text, problem });
        self
    }

    /// What a screen reader says in place of the title and the number.
    pub(crate) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    fn spoken(&self) -> String {
        match (&self.name, &self.badge) {
            (Some(name), _) => name.clone(),
            (None, Some(badge)) => format!("{}, {}", self.title, badge.text),
            (None, None) => self.title.clone(),
        }
    }
}

impl<T, S: Into<String>> From<(T, S)> for Tab<T> {
    fn from((value, title): (T, S)) -> Self {
        Self::new(value, title)
    }
}

/// What [`TabStrip::show`] gives back.
pub(crate) struct Shown {
    /// The person selected another tab.
    pub(crate) changed: bool,
    /// The person pressed a tab, also when it is the selected one.
    pub(crate) pressed: bool,
    /// The selected tab, for [`panel`].
    pub(crate) selected: Id,
    /// What the tabs leave of the strip, at its right.
    pub(crate) rest: Rect,
}

/// The tabs of one place, with a line below the whole strip.
#[must_use = "tabs are only drawn by `show`"]
pub(crate) struct TabStrip<T> {
    name: String,
    tabs: Vec<Tab<T>>,
    inset: f32,
}

/// A tab with its text laid out.
struct Laid {
    title: Arc<Galley>,
    badge: Option<Arc<Galley>>,
    padding: f32,
    width: f32,
}

impl<T: Clone + PartialEq> TabStrip<T> {
    /// `name` says to a screen reader what the tabs belong to.
    pub(crate) fn new(
        name: impl Into<String>,
        tabs: impl IntoIterator<Item = impl Into<Tab<T>>>,
    ) -> Self {
        Self {
            name: name.into(),
            tabs: tabs.into_iter().map(Into::into).collect(),
            inset: 0.0,
        }
    }

    /// Room before the first tab, where the strip goes to the edge of its panel.
    pub(crate) fn inset(mut self, inset: f32) -> Self {
        self.inset = inset;
        self
    }

    /// Draws the strip as wide as there is room, and sets `value` to the tab that was selected.
    /// Tabs without room get closer together, and then scroll sideways.
    pub(crate) fn show(self, ui: &mut Ui, value: &mut T) -> Shown {
        let id = ui.scope_id().with(("tabs", &self.name));
        let size = vec2(ui.available_width(), tab::HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        let mut laid: Vec<_> = self.tabs.iter().map(|tab| lay_out(ui, tab)).collect();
        let chosen = self.tabs.iter().position(|tab| tab.value == *value);
        let mut shown = Shown {
            changed: false,
            pressed: false,
            selected: id.with(chosen.unwrap_or(0)),
            rest: rect,
        };
        let place = rect.with_min_x(rect.left() + self.inset);
        let list = UiBuilder::new()
            .id_salt(id)
            .max_rect(place)
            .accessibility_role(Kind::TabList);
        let mut list = ui.new_child(list);
        let count = self.tabs.len();
        list.ctx().accesskit_node_builder(list.unique_id(), |node| {
            node.set_label(self.name.clone());
            node.set_size_of_set(count);
        });
        squeeze(&mut laid, place.width());
        let wanted: f32 = laid.iter().map(|laid| laid.width).sum();
        shown.rest = rect.with_min_x((place.left() + wanted).min(rect.right()));
        let mut draw = |ui: &mut Ui| {
            let picked = self.draw(ui, id, &laid, chosen);
            shown.pressed = picked.is_some();
            if let Some(picked) = picked.filter(|picked| Some(*picked) != chosen) {
                *value = self.tabs[picked].value.clone();
                shown.changed = true;
                shown.selected = id.with(picked);
            }
        };
        if wanted <= place.width() + 0.5 {
            draw(&mut list);
        } else {
            list.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .auto_shrink(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut list, |ui| draw(ui));
        }
        shown
    }

    /// Draws the tabs in one row, and gives the one that was picked.
    fn draw(&self, ui: &mut Ui, id: Id, laid: &[Laid], chosen: Option<usize>) -> Option<usize> {
        let controls: Vec<_> = (0..laid.len())
            .map(|index| (id.with(index), true))
            .collect();
        let roving = Roving::new(ui, &controls, chosen, Arrows::Across);
        // A tab that came to the front by something else than a click may be out of sight.
        let seen = id.with("seen");
        let before = ui.data(|data| data.get_temp::<Option<usize>>(seen));
        ui.data_mut(|data| data.insert_temp(seen, chosen));
        let wide: f32 = laid.iter().map(|laid| laid.width).sum();
        let (row, _) = ui.allocate_exact_size(vec2(wide, tab::HEIGHT), Sense::hover());
        let mut left = row.left();
        let mut picked = None;
        for (index, (tab, laid)) in self.tabs.iter().zip(laid).enumerate() {
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(laid.width, row.height()));
            left = rect.right();
            let response = ui.interact(rect, controls[index].0, roving.sense(index));
            let selected = Some(index) == chosen;
            describe(ui, &response, &tab.spoken(), index, selected);
            paint(ui, &response, tab, laid, selected);
            let revealed = selected && before != Some(chosen);
            if revealed || roving.moved == Some(index) || response.gained_focus() {
                ui.scroll_to_rect(rect, None);
            }
            if response.clicked() {
                picked = Some(index);
            }
        }
        picked
    }
}

fn lay_out<T>(ui: &Ui, tab: &Tab<T>) -> Laid {
    let lay = |text: &str, size: f32| {
        let font = FontId::proportional(size);
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
    };
    let title = lay(&tab.title, text::BODY);
    let badge = tab
        .badge
        .as_ref()
        .map(|badge| lay(&badge.text, text::CAPTION));
    let beside = badge
        .as_ref()
        .map_or(0.0, |badge| tab::BADGE_GAP + badge_width(badge));
    Laid {
        width: 2.0 * tab::PADDING + title.size().x + beside,
        padding: tab::PADDING,
        title,
        badge,
    }
}

/// Takes from the padding what the tabs need to fit in `room`, as far as there is enough of it.
fn squeeze(laid: &mut [Laid], room: f32) {
    let over = laid.iter().map(|laid| laid.width).sum::<f32>() - room;
    let less = (over / (2.0 * laid.len() as f32)).clamp(0.0, tab::PADDING - tab::TIGHT);
    for laid in laid {
        laid.padding -= less;
        laid.width -= 2.0 * less;
    }
}

fn badge_width(text: &Galley) -> f32 {
    (text.size().x + 10.0).max(tab::BADGE)
}

fn describe(ui: &Ui, response: &Response, name: &str, index: usize, selected: bool) {
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Tab, enabled, name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(selected);
        node.set_position_in_set(index);
    });
    Roving::describe(ui, response);
}

fn paint<T>(ui: &Ui, response: &Response, tab: &Tab<T>, laid: &Laid, selected: bool) {
    let rect = response.rect;
    if !ui.is_rect_visible(rect) {
        return;
    }
    let inner = rect.shrink2(vec2(2.0, 4.0));
    if response.hovered() && !selected {
        ui.painter().rect_filled(inner, radius::SMALL, pal().hover);
    }
    let ink = if selected || response.hovered() {
        pal().ink
    } else {
        pal().muted
    };
    let at = pos2(rect.left() + laid.padding, rect.center().y);
    if selected {
        let font = FontId::proportional(text::BODY);
        paint_semibold(ui, at, egui::Align2::LEFT_CENTER, &tab.title, font, ink);
    } else {
        let at = at - vec2(0.0, laid.title.size().y / 2.0);
        ui.painter().galley(at, Arc::clone(&laid.title), ink);
    }
    if let (Some(badge), Some(galley)) = (&tab.badge, &laid.badge) {
        let left = at.x + laid.title.size().x + tab::BADGE_GAP;
        let size = vec2(badge_width(galley), tab::BADGE);
        let pill = Rect::from_min_size(pos2(left, at.y - size.y / 2.0), size);
        let (fill, ink) = if badge.problem {
            (pal().error, pal().on_accent)
        } else {
            (pal().soft_line, pal().ink)
        };
        ui.painter().rect_filled(pill, tab::BADGE / 2.0, fill);
        let at = pill.center() - galley.size() / 2.0;
        ui.painter().galley(at, Arc::clone(galley), ink);
    }
    if selected {
        let line = Rect::from_min_max(
            pos2(rect.left() + tab::LINE_INSET, rect.bottom() - tab::LINE),
            pos2(rect.right() - tab::LINE_INSET, rect.bottom()),
        );
        ui.painter().rect_filled(line, 1.0, pal().accent);
    }
    focus_ring_in(ui, response, inner, radius::SMALL);
}

/// What the tab `selected` of a [`Shown`] strip switches. A screen reader names it after the tab.
pub(crate) fn panel<R>(ui: &mut Ui, selected: Id, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let builder = UiBuilder::new().accessibility_role(Kind::TabPanel);
    let panel = ui.scope_builder(builder, |ui| {
        ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
            node.push_labelled_by(selected.accesskit_id());
        });
        contents(ui)
    });
    panel.inner
}

#[cfg(test)]
mod tests;
