//! Tabs: they switch what one place shows, and exactly one of them is selected.
//!
//! A [`TabStrip`] draws them, and [`panel`] is what they switch. To choose a value or a way to show
//! something, use [`crate::segmented`].

use egui::accesskit::Role as Kind;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, FontId, Galley, Id, Key, Layout, Modifiers, Pos2, Rect, Response, Role, Sense,
    Stroke, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

use crate::button::focus_ring_in;
use crate::pal;
use crate::roving::{Arrows, Roving};
use crate::theme::{control, radius, tab, text};
use crate::ui::menu_icons::{self, MenuIcon};

/// The number beside a title.
struct Badge {
    text: String,
    problem: bool,
}

/// Paints what stands before a title, around a point; also told whether the tab is selected.
type Icon = Box<dyn Fn(&Ui, Pos2, bool)>;

/// One tab of a [`TabStrip`].
pub(crate) struct Tab<T> {
    value: T,
    title: String,
    badge: Option<Badge>,
    name: Option<String>,
    id: Option<Id>,
    icon: Option<(f32, Icon)>,
    hint: Option<String>,
    /// The name of the button that closes it.
    close: Option<String>,
    unsaved: bool,
}

impl<T> Tab<T> {
    pub(crate) fn new(value: T, title: impl Into<String>) -> Self {
        Self {
            value,
            title: title.into(),
            badge: None,
            name: None,
            id: None,
            icon: None,
            hint: None,
            close: None,
            unsaved: false,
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

    /// What the tab is about. Use it where tabs come, go or change places: without it a tab is
    /// known by its place, and a click or the focus could go to the one that moves there.
    pub(crate) fn about(mut self, what: impl std::hash::Hash + std::fmt::Debug) -> Self {
        self.id = Some(Id::unique(("tab", what)));
        self
    }

    /// Something 16 points wide before the title, painted around the point that `paint` gets. It
    /// is only seen, so a state that it shows belongs to the [`Tab::name`] too.
    pub(crate) fn icon(self, paint: impl Fn(&Ui, Pos2, bool) + 'static) -> Self {
        self.wide_icon(control::ICON, paint)
    }

    /// The same for what is wider, such as the letters of a file type.
    pub(crate) fn wide_icon(
        mut self,
        width: f32,
        paint: impl Fn(&Ui, Pos2, bool) + 'static,
    ) -> Self {
        self.icon = Some((width, Box::new(paint)));
        self
    }

    /// The tooltip.
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The tab can be closed: with its button, the middle button of the mouse or Delete. `name`
    /// is the name of the button, such as "Close main.rs".
    pub(crate) fn closable(mut self, name: impl Into<String>) -> Self {
        self.close = Some(name.into());
        self
    }

    /// It has changes that are not saved: a dot takes the place of the button that closes it, until
    /// the pointer is there, and a screen reader says so.
    pub(crate) fn unsaved(mut self, unsaved: bool) -> Self {
        self.unsaved = unsaved;
        self
    }

    fn spoken(&self) -> String {
        let name = match (&self.name, &self.badge) {
            (Some(name), _) => name.clone(),
            (None, Some(badge)) => format!("{}, {}", self.title, badge.text),
            (None, None) => self.title.clone(),
        };
        if self.unsaved {
            t!("tabs.unsaved", name = name).into_owned()
        } else {
            name
        }
    }
}

impl<T, S: Into<String>> From<(T, S)> for Tab<T> {
    fn from((value, title): (T, S)) -> Self {
        Self::new(value, title)
    }
}

/// What [`TabStrip::show`] gives back.
pub(crate) struct Shown<T> {
    /// The person selected another tab.
    pub(crate) changed: bool,
    /// The person pressed a tab, also when it is the selected one.
    pub(crate) pressed: bool,
    /// The person wants to close this tab.
    pub(crate) closed: Option<T>,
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
    room: f32,
    in_front: bool,
    movable: bool,
}

/// A tab with its text laid out.
struct Laid {
    title: Arc<Galley>,
    /// The room of the title, the same whether the tab is selected or not.
    title_width: f32,
    badge: Option<Arc<Galley>>,
    padding: f32,
    width: f32,
}

/// What a press or a key did in the strip.
#[derive(Default)]
struct Done {
    picked: Option<usize>,
    closed: Option<usize>,
}

/// A tab that had the focus when it was asked to close. The focus goes to its neighbor once it is
/// gone, which can be after a question.
#[derive(Clone, Copy)]
struct Closing {
    tab: Id,
    index: usize,
    /// For how many frames something else has the focus although the tab is gone.
    waited: u8,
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
            room: 0.0,
            in_front: true,
            movable: false,
        }
    }

    /// Room before the first tab, where the strip goes to the edge of its panel.
    pub(crate) fn inset(mut self, inset: f32) -> Self {
        self.inset = inset;
        self
    }

    /// Room that the tabs leave at the right for buttons, which go into [`Shown::rest`].
    pub(crate) fn room(mut self, room: f32) -> Self {
        self.room = room;
        self
    }

    /// Whether commands go to what the strip shows. Where several places have tabs, such as the
    /// panes of the editor, the line of the others is pale.
    pub(crate) fn in_front(mut self, in_front: bool) -> Self {
        self.in_front = in_front;
        self
    }

    /// Tabs can be dragged. What a drag does is up to the `inside` of [`TabStrip::show_with`].
    pub(crate) fn movable(mut self) -> Self {
        self.movable = true;
        self
    }

    /// Draws the strip as wide as there is room, and sets `value` to the tab that was selected.
    /// Tabs without room get closer together, and then scroll sideways.
    pub(crate) fn show(self, ui: &mut Ui, value: &mut T) -> Shown<T> {
        self.show_with(ui, value, |_, _| {})
    }

    /// Like [`TabStrip::show`]; `inside` gets the responses of the tabs in their order, for menus
    /// and drags, and draws inside the part that scrolls.
    pub(crate) fn show_with(
        self,
        ui: &mut Ui,
        value: &mut T,
        inside: impl FnOnce(&mut Ui, &[Response]),
    ) -> Shown<T> {
        let id = ui.scope_id().with(("tabs", &self.name));
        let size = vec2(ui.available_width(), tab::HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        let chosen = self.tabs.iter().position(|tab| tab.value == *value);
        let lay = |(index, tab)| lay_out(ui, tab, Some(index) == chosen);
        let mut laid: Vec<_> = self.tabs.iter().enumerate().map(lay).collect();
        let ids = self.tabs.iter().enumerate();
        let ids: Vec<_> = ids
            .map(|(index, tab)| tab.id.map_or_else(|| id.with(index), |own| id.with(own)))
            .collect();
        let mut shown = Shown {
            changed: false,
            pressed: false,
            closed: None,
            selected: chosen.map_or(id, |chosen| ids[chosen]),
            rest: rect,
        };
        if self.tabs.is_empty() {
            return shown;
        }
        let left = rect.left() + self.inset;
        let place =
            Rect::from_x_y_ranges(left..=(rect.right() - self.room).max(left), rect.y_range());
        let list = UiBuilder::new()
            .id_salt(id)
            .max_rect(place)
            .layout(Layout::left_to_right(Align::Min))
            .accessibility_role(Kind::TabList);
        let mut list = ui.new_child(list);
        let count = self.tabs.len();
        list.ctx().accesskit_node_builder(list.unique_id(), |node| {
            node.set_label(self.name.clone());
            node.set_size_of_set(count);
        });
        squeeze(&mut laid, place.width());
        let wanted: f32 = laid.iter().map(|laid| laid.width).sum();
        shown.rest = rect.with_min_x((place.left() + wanted).min(place.right()));
        let draw = |ui: &mut Ui| {
            let (done, responses) = self.draw(ui, id, &ids, &laid, chosen);
            shown.pressed = done.picked.is_some();
            shown.closed = done.closed.map(|index| self.tabs[index].value.clone());
            if let Some(picked) = done.picked.filter(|picked| Some(*picked) != chosen) {
                *value = self.tabs[picked].value.clone();
                shown.changed = true;
                shown.selected = ids[picked];
            }
            inside(ui, &responses);
        };
        if wanted <= place.width() + 0.5 {
            draw(&mut list);
        } else {
            list.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .auto_shrink(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut list, draw);
        }
        shown
    }

    /// Draws the tabs in one row.
    fn draw(
        &self,
        ui: &mut Ui,
        id: Id,
        ids: &[Id],
        laid: &[Laid],
        chosen: Option<usize>,
    ) -> (Done, Vec<Response>) {
        settle_focus(ui, id, ids);
        let controls: Vec<_> = ids.iter().map(|id| (*id, true)).collect();
        let roving = Roving::new(ui, &controls, chosen, Arrows::Across);
        // A tab that came to the front by something else than a click may be out of sight, and so
        // may the button of one that can be closed from now on.
        let seen = id.with("seen");
        let now = chosen.map(|chosen| (ids[chosen], self.tabs[chosen].close.is_some()));
        let before = ui.data(|data| data.get_temp::<Option<(Id, bool)>>(seen));
        ui.data_mut(|data| data.insert_temp(seen, now));
        let wide: f32 = laid.iter().map(|laid| laid.width).sum();
        let (row, _) = ui.allocate_exact_size(vec2(wide, tab::HEIGHT), Sense::hover());
        let mut left = row.left();
        let mut done = Done::default();
        let mut responses = Vec::with_capacity(laid.len());
        for (index, (tab, laid)) in self.tabs.iter().zip(laid).enumerate() {
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(laid.width, row.height()));
            left = rect.right();
            let mut sense = roving.sense(index);
            if self.movable {
                sense |= Sense::DRAG;
            }
            let mut response = ui.interact(rect, ids[index], sense);
            let selected = Some(index) == chosen;
            describe(ui, &response, &tab.spoken(), index, selected);
            let close = tab.close.as_ref();
            let close = close.map(|name| close_button(ui, &response, laid, name));
            self.paint(ui, &response, close.as_ref(), index, laid, selected);
            let revealed = selected && before != Some(now);
            if revealed || roving.moved == Some(index) || response.gained_focus() {
                ui.scroll_to_rect(rect, None);
            }
            let cut = laid.title.elided.then_some(&tab.title);
            if let Some(hint) = tab.hint.as_ref().or(cut) {
                response = response.on_hover_text(hint);
            }
            if response.clicked() {
                done.picked = Some(index);
            }
            if close.is_some_and(|close| closes(ui, &response, &close)) {
                done.closed = Some(index);
                if response.has_focus() {
                    let closing = Closing {
                        tab: ids[index],
                        index,
                        waited: 0,
                    };
                    ui.data_mut(|data| data.insert_temp(id.with("closing"), closing));
                }
            }
            responses.push(response);
        }
        (done, responses)
    }

    fn paint(
        &self,
        ui: &Ui,
        response: &Response,
        close: Option<&Response>,
        index: usize,
        laid: &Laid,
        selected: bool,
    ) {
        let tab = &self.tabs[index];
        let rect = response.rect;
        if !ui.is_rect_visible(rect) {
            return;
        }
        let closing = close.is_some_and(Response::hovered);
        let hovered = response.hovered() || closing;
        let inner = rect.shrink2(vec2(2.0, 4.0));
        if hovered && !selected {
            ui.painter().rect_filled(inner, radius::SMALL, pal().hover);
        }
        let ink = if selected || hovered {
            pal().ink
        } else {
            pal().muted
        };
        let mut at = pos2(rect.left() + laid.padding, rect.center().y);
        if let Some((width, icon)) = &tab.icon {
            icon(ui, at + vec2(width / 2.0, 0.0), selected);
            at.x += width + tab::ICON_GAP;
        }
        let title = at - vec2(0.0, laid.title.size().y / 2.0);
        ui.painter().galley(title, Arc::clone(&laid.title), ink);
        if let (Some(badge), Some(galley)) = (&tab.badge, &laid.badge) {
            let left = at.x + laid.title_width + tab::BADGE_GAP;
            paint_badge(ui, pos2(left, at.y), badge, galley);
        }
        let end = laid.end(rect);
        if tab.unsaved && !closing {
            ui.painter().circle_filled(end.center(), 4.0, pal().amber);
        } else if let Some(close) = close {
            if closing {
                // It says that a click here closes the tab, and does not select it.
                let part = if close.is_pointer_button_down_on() {
                    tab::CLOSE_PRESSED
                } else {
                    tab::CLOSE_HOVER
                };
                let square = Rect::from_center_size(end.center(), Vec2::splat(tab::CLOSE));
                let fill = pal().ink.gamma_multiply(part);
                ui.painter().rect_filled(square, tab::CLOSE_RADIUS, fill);
            }
            let ink = if closing { pal().ink } else { pal().muted };
            menu_icons::paint(ui, end, MenuIcon::X, ink);
        }
        if selected {
            let line = Rect::from_min_max(
                pos2(rect.left() + tab::LINE_INSET, rect.bottom() - tab::LINE),
                pos2(rect.right() - tab::LINE_INSET, rect.bottom()),
            );
            let color = if self.in_front {
                pal().accent
            } else {
                pal().muted.gamma_multiply(0.45)
            };
            ui.painter().rect_filled(line, 1.0, color);
        }
        focus_ring_in(ui, response, inner, radius::SMALL);
    }
}

impl Laid {
    /// The place of the button that closes the tab in `rect`, and of the dot.
    fn end(&self, rect: Rect) -> Rect {
        let right = rect.right() - self.padding + tab::CLOSE_OUT;
        let center = pos2(right - control::ICON / 2.0, rect.center().y);
        Rect::from_center_size(center, Vec2::splat(control::ICON))
    }
}

/// Moves the focus from a tab that was closed to the one that is next to it now.
fn settle_focus(ui: &Ui, strip: Id, ids: &[Id]) {
    let key = strip.with("closing");
    let Some(mut closing) = ui.data(|data| data.get_temp::<Closing>(key)) else {
        return;
    };
    let focused = ui.memory(egui::Memory::focused);
    let elsewhere = focused.is_some_and(|focused| focused != closing.tab);
    let keep = if ids.contains(&closing.tab) {
        // The question about it may have been cancelled: then this ends with the next step in
        // the strip or with the mouse.
        !focused.is_some_and(|focused| focused != closing.tab && ids.contains(&focused))
            && !ui.input(|input| input.pointer.any_pressed())
    } else if elsewhere {
        closing.waited += 1;
        closing.waited <= 3
    } else {
        ui.memory_mut(|memory| memory.request_focus(ids[closing.index.min(ids.len() - 1)]));
        ui.ctx().request_repaint();
        false
    };
    ui.data_mut(|data| {
        if keep {
            data.insert_temp(key, closing);
        } else {
            data.remove::<Closing>(key);
        }
    });
}

/// The button that closes a tab. The keyboard has Delete, so the Tab key passes over it.
fn close_button(ui: &Ui, tab: &Response, laid: &Laid, name: &str) -> Response {
    let center = laid.end(tab.rect).center();
    let rect = Rect::from_center_size(center, Vec2::splat(tab::CLOSE_TARGET));
    let response = ui.interact(rect, tab.id.with("close"), Sense::CLICK);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    response.on_hover_text(name)
}

/// Whether the person closes the tab in this frame.
fn closes(ui: &Ui, tab: &Response, close: &Response) -> bool {
    let key = tab.has_focus()
        && ui.is_enabled()
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Delete));
    key || close.clicked() || close.middle_clicked() || tab.middle_clicked()
}

fn lay_out<T>(ui: &Ui, tab: &Tab<T>, selected: bool) -> Laid {
    let ink = Color32::PLACEHOLDER;
    let title = |weight| {
        let format = text::weighted(text::BODY, weight, ink);
        let mut job = LayoutJob::single_section(tab.title.clone(), format);
        job.wrap = TextWrapping::truncate_at_width(tab::TITLE);
        ui.painter().layout_job(job)
    };
    // Selecting a tab does not move the others.
    let normal = title(text::NORMAL);
    let title_width = normal.size().x;
    let title = if selected {
        title(text::SEMIBOLD)
    } else {
        normal
    };
    let badge = tab.badge.as_ref().map(|badge| {
        let font = FontId::proportional(text::CAPTION);
        ui.painter().layout_no_wrap(badge.text.clone(), font, ink)
    });
    let mut width = 2.0 * tab::PADDING + title_width;
    if let Some((icon, _)) = &tab.icon {
        width += icon + tab::ICON_GAP;
    }
    if let Some(badge) = &badge {
        width += tab::BADGE_GAP + badge_width(badge);
    }
    if tab.close.is_some() || tab.unsaved {
        width += tab::CLOSE_GAP + control::ICON - tab::CLOSE_OUT;
    }
    Laid {
        width,
        padding: tab::PADDING,
        title,
        title_width,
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

/// The number beside a title, from `at` to the right.
fn paint_badge(ui: &Ui, at: Pos2, badge: &Badge, galley: &Arc<Galley>) {
    let size = vec2(badge_width(galley), tab::BADGE);
    let pill = Rect::from_min_size(pos2(at.x, at.y - size.y / 2.0), size);
    let (fill, ink) = if badge.problem {
        (pal().error, pal().on_accent)
    } else {
        (pal().soft_line, pal().ink)
    };
    ui.painter().rect_filled(pill, tab::BADGE / 2.0, fill);
    let at = pill.center() - galley.size() / 2.0;
    ui.painter().galley(at, Arc::clone(galley), ink);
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
