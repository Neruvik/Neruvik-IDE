//! The bars at the edges of the window: buttons that open and hide panels, and a few that open
//! something else.
//!
//! They are buttons and not [`crate::tabs`], because a second click hides the panel and several
//! panels can be open at once.

use egui::accesskit::{Action, Orientation, Role as Kind};
use egui::{
    Align, Align2, Context, FontId, Galley, Id, Key, Layout, Modifiers, Pos2, Rect, Response, Role,
    Sense, Stroke, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

use crate::button::focus_ring_in;
use crate::pal;
use crate::roving::{Arrows, Roving};
use crate::theme::{bar, control, radius, text};
use crate::ui::panel_icons::PanelIcon;

/// The edge of the window that a bar is at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Side {
    Left,
    Right,
    Bottom,
}

/// The number beside a title.
struct Count {
    text: String,
    problem: bool,
}

/// One button of a [`ButtonBar`].
pub(crate) struct BarButton<T> {
    value: T,
    icon: PanelIcon,
    title: String,
    name: Option<String>,
    /// Whether its panel is open, and the ID of that panel.
    panel: Option<(bool, Id)>,
    lit: bool,
    news: Option<News>,
    count: Option<Count>,
}

impl<T> BarButton<T> {
    /// A button that opens something else than a panel.
    pub(crate) fn new(value: T, icon: PanelIcon, title: impl Into<String>) -> Self {
        Self {
            value,
            icon,
            title: title.into(),
            name: None,
            panel: None,
            lit: false,
            news: None,
            count: None,
        }
    }

    /// It opens and hides a panel, which has the ID `id` while it is open. The button can be
    /// dragged and has a menu.
    pub(crate) fn panel(mut self, open: bool, id: Id) -> Self {
        self.panel = Some((open, id));
        self.lit = open;
        self
    }

    /// What it opens is in front. A button of a panel looks like this while the panel is open.
    pub(crate) fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    /// Something new is there: a dot, and `name` says what it is, such as "Git, new changes".
    pub(crate) fn news(mut self, name: impl Into<String>) -> Self {
        self.news = Some(News::Changed);
        self.name = Some(name.into());
        self
    }

    /// Something runs behind it, or failed there: a dot in the color of that. `name` says it.
    pub(crate) fn runs(mut self, failed: bool, name: impl Into<String>) -> Self {
        self.news = Some(if failed { News::Failed } else { News::Running });
        self.name = Some(name.into());
        self
    }

    /// How many things are there, red when it is about a problem. `name` says what is counted,
    /// such as "Problems, 3 errors". Only the bar at the bottom has room for it.
    pub(crate) fn count(mut self, count: usize, problem: bool, name: impl Into<String>) -> Self {
        let text = count.to_string();
        self.count = Some(Count { text, problem });
        self.name = Some(name.into());
        self
    }

    fn spoken(&self) -> &str {
        self.name.as_ref().unwrap_or(&self.title)
    }
}

/// What the dot of a button stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum News {
    Changed,
    Running,
    Failed,
}

/// What a button did in this frame.
pub(crate) struct Used<T> {
    pub(crate) value: T,
    pub(crate) response: Response,
    /// The keyboard or assistive technology asks for its menu.
    pub(crate) menu: bool,
}

/// The buttons of one edge.
#[must_use = "a bar is only drawn by `show`"]
pub(crate) struct ButtonBar<T> {
    name: String,
    side: Side,
    labels: bool,
    groups: Vec<Vec<BarButton<T>>>,
    end: Vec<BarButton<T>>,
}

/// The ID of the button for `value`, the same in every bar.
pub(crate) fn button_id(value: impl Hash + Debug) -> Id {
    Id::unique(("bar-button", value))
}

/// Whether a button of a bar has the keyboard focus: then Shift+F10 opens its menu.
pub(crate) fn has_focus(ctx: &Context) -> bool {
    let focused = ctx.memory(egui::Memory::focused);
    let last = ctx.data(|data| data.get_temp::<Id>(Id::unique("bar-focus")));
    focused.is_some() && focused == last
}

impl<T: Copy + Hash + Debug> ButtonBar<T> {
    /// `name` says to a screen reader which bar it is.
    pub(crate) fn new(name: impl Into<String>, side: Side) -> Self {
        Self {
            name: name.into(),
            side,
            labels: true,
            groups: Vec::new(),
            end: Vec::new(),
        }
    }

    /// Without labels the names are in tooltips.
    pub(crate) fn labels(mut self, labels: bool) -> Self {
        self.labels = labels;
        self
    }

    /// Buttons that belong together. A line divides the groups of a bar at a side.
    pub(crate) fn group(mut self, buttons: impl IntoIterator<Item = BarButton<T>>) -> Self {
        let buttons: Vec<_> = buttons.into_iter().collect();
        if !buttons.is_empty() {
            self.groups.push(buttons);
        }
        self
    }

    /// Buttons at the other end of the bar, which do not scroll with the rest.
    pub(crate) fn end(mut self, buttons: impl IntoIterator<Item = BarButton<T>>) -> Self {
        self.end = buttons.into_iter().collect();
        self
    }

    fn vertical(&self) -> bool {
        self.side != Side::Bottom
    }

    /// Draws the bar in the room that is left in `ui`.
    pub(crate) fn show(self, ui: &mut Ui, atlas: Option<&egui::TextureHandle>) -> Vec<Used<T>> {
        let id = ui.scope_id().with(("bar", &self.name));
        let area = ui.available_rect_before_wrap();
        ui.advance_cursor_after_rect(area);
        let vertical = self.vertical();
        let layout = if vertical {
            Layout::top_down(Align::Min)
        } else {
            Layout::left_to_right(Align::Min)
        };
        let list = UiBuilder::new()
            .id_salt(id)
            .max_rect(area)
            .layout(layout)
            .accessibility_role(Kind::Toolbar);
        let mut list = ui.new_child(list);
        list.ctx().accesskit_node_builder(list.unique_id(), |node| {
            node.set_label(self.name.clone());
            node.set_orientation(if vertical {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            });
        });
        let all = self.groups.iter().flatten().chain(&self.end);
        let controls: Vec<_> = all.map(|button| (button_id(button.value), true)).collect();
        // Tab comes back to the button that was used last.
        let last = list.data(|data| data.get_temp::<Id>(id));
        let last = controls.iter().position(|(id, _)| Some(*id) == last);
        let arrows = if vertical {
            Arrows::Down
        } else {
            Arrows::Across
        };
        let roving = Roving::new(&list, &controls, last, arrows);
        let focused = list.memory(egui::Memory::focused);
        if let Some(focused) = focused.filter(|focus| controls.iter().any(|(id, _)| id == focus)) {
            list.data_mut(|data| {
                data.insert_temp(id, focused);
                data.insert_temp(Id::unique("bar-focus"), focused);
            });
        }
        let shown = Shown {
            side: self.side,
            labels: self.labels,
            atlas,
            roving: &roving,
        };
        let (rest, end) = shown.split(&list, area, &self.end);
        let mut used = Vec::with_capacity(controls.len());
        let mut inner = list.new_child(UiBuilder::new().id_salt("buttons").max_rect(rest));
        inner.style_mut().always_scroll_the_only_direction = true;
        let scroll = if vertical {
            egui::ScrollArea::vertical()
        } else {
            egui::ScrollArea::horizontal()
        };
        scroll
            .auto_shrink(false)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            // Dragging moves the panels.
            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .show(&mut inner, |ui| shown.groups(ui, &self.groups, &mut used));
        let from = used.len();
        let mut at = end.min;
        for (index, button) in self.end.iter().enumerate() {
            let size = shown.size(&list, button);
            let rect = Rect::from_min_size(at, size);
            used.push(shown.button(&list, from + index, rect, button));
            at += shown.step(size);
        }
        used
    }
}

/// How the buttons of a bar are drawn in this frame.
struct Shown<'a> {
    side: Side,
    labels: bool,
    atlas: Option<&'a egui::TextureHandle>,
    roving: &'a Roving,
}

impl Shown<'_> {
    /// How far the next button is.
    fn step(&self, size: Vec2) -> Vec2 {
        if self.side == Side::Bottom {
            vec2(size.x + bar::SPACING, 0.0)
        } else {
            vec2(0.0, size.y + bar::SPACING)
        }
    }

    /// The room for the buttons that scroll, and the one for those at the end.
    fn split<T>(&self, ui: &Ui, area: Rect, end: &[BarButton<T>]) -> (Rect, Rect) {
        let steps = end.iter().map(|button| self.step(self.size(ui, button)));
        let room: Vec2 = steps.fold(Vec2::ZERO, |all, step| all + step);
        let corner = area.max - room;
        if self.side == Side::Bottom {
            area.split_left_right_at_x(corner.x.max(area.left()))
        } else {
            area.split_top_bottom_at_y(corner.y.max(area.top()))
        }
    }

    fn groups<T: Copy + Hash + Debug>(
        &self,
        ui: &mut Ui,
        groups: &[Vec<BarButton<T>>],
        used: &mut Vec<Used<T>>,
    ) {
        let bottom = self.side == Side::Bottom;
        let line = if bottom { 0.0 } else { bar::LINE_ROOM };
        let sizes: Vec<Vec<_>> = groups
            .iter()
            .map(|group| group.iter().map(|button| self.size(ui, button)).collect())
            .collect();
        let steps = sizes.iter().flatten().map(|size| self.step(*size));
        let whole: Vec2 = steps.fold(Vec2::ZERO, |all, step| all + step);
        let whole = if bottom {
            vec2(whole.x, bar::BUTTON)
        } else {
            let lines = groups.len().saturating_sub(1) as f32 * (line + bar::SPACING);
            vec2(ui.available_width(), whole.y + lines)
        };
        let (room, _) = ui.allocate_exact_size(whole, Sense::hover());
        let mut at = room.min;
        for (place, (group, sizes)) in groups.iter().zip(&sizes).enumerate() {
            if place > 0 && !bottom {
                let half = if self.labels { 16.0 } else { 11.0 };
                let center = pos2(room.left() + sizes[0].x / 2.0, at.y + line / 2.0);
                let stroke = Stroke::new(1.0_f32, pal().line);
                ui.painter()
                    .hline(center.x - half..=center.x + half, center.y, stroke);
                at.y += line + bar::SPACING;
            }
            for (button, size) in group.iter().zip(sizes) {
                let rect = Rect::from_min_size(at, *size);
                used.push(self.button(ui, used.len(), rect, button));
                at += self.step(*size);
            }
        }
    }

    fn size<T>(&self, ui: &Ui, button: &BarButton<T>) -> Vec2 {
        match (self.side, self.labels) {
            (Side::Bottom, _) => vec2(self.lay_out(ui, button).width, bar::BUTTON),
            (_, true) => bar::LABELED,
            (_, false) => bar::ICON,
        }
    }

    /// The parts of a button of the bar at the bottom.
    fn lay_out<T>(&self, ui: &Ui, button: &BarButton<T>) -> Laid {
        let lay = |text: &str, size: f32| {
            let font = FontId::proportional(size);
            let ink = egui::Color32::PLACEHOLDER;
            ui.painter().layout_no_wrap(text.to_owned(), font, ink)
        };
        let title = self.labels.then(|| lay(&button.title, text::SMALL));
        let count = button.count.as_ref();
        let count = count.map(|count| lay(&count.text, text::CAPTION));
        // Beside the icon alone there is one point more on both sides.
        let (left, right) = if self.labels { (8.0, 10.0) } else { (9.0, 9.0) };
        let mut width = left + control::ICON;
        if let Some(title) = &title {
            width += bar::GAP + title.size().x;
        }
        width += match &count {
            Some(count) => bar::GAP + badge_width(count) + right - 2.0,
            None => right,
        };
        if self.dot_after(button) {
            width += bar::GAP + bar::DOT;
        }
        Laid {
            title,
            count,
            left,
            width,
        }
    }

    /// At the bottom the dot of what runs has room after the title.
    fn dot_after<T>(&self, button: &BarButton<T>) -> bool {
        let runs = button.news.is_some_and(|news| news != News::Changed);
        self.side == Side::Bottom && self.labels && runs
    }

    fn button<T: Copy + Hash + Debug>(
        &self,
        ui: &Ui,
        index: usize,
        rect: Rect,
        button: &BarButton<T>,
    ) -> Used<T> {
        let mut sense = self.roving.sense(index);
        if button.panel.is_some() {
            sense |= Sense::DRAG;
        }
        let response = ui.interact(rect, button_id(button.value), sense);
        describe(ui, &response, button);
        if self.roving.moved == Some(index) || response.gained_focus() {
            ui.scroll_to_rect(rect, None);
        }
        if ui.is_rect_visible(rect) {
            self.paint(ui, &response, button);
        }
        let menu = button.panel.is_some() && asks_for_menu(ui, &response);
        let response = if self.labels {
            response
        } else {
            response.on_hover_text(button.spoken())
        };
        Used {
            value: button.value,
            response,
            menu,
        }
    }

    fn paint<T>(&self, ui: &Ui, response: &Response, button: &BarButton<T>) {
        let rect = response.rect;
        let (fill, ink) = if button.lit {
            (Some(pal().active), pal().active_ink)
        } else if response.hovered() {
            (Some(pal().hover), pal().ink)
        } else {
            (None, pal().muted)
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, radius::SMALL, fill);
        }
        let icon = |center: Pos2| {
            button
                .icon
                .paint(ui, self.atlas, center, control::ICON, ink);
        };
        match (self.side, self.labels) {
            (Side::Bottom, _) => {
                let laid = self.lay_out(ui, button);
                let mut at = pos2(rect.left() + laid.left, rect.center().y);
                icon(at + vec2(control::ICON / 2.0, 0.0));
                at.x += control::ICON + bar::GAP;
                if let Some(title) = laid.title {
                    let width = title.size().x;
                    let top = at - vec2(0.0, title.size().y / 2.0);
                    ui.painter().galley(top, title, ink);
                    at.x += width + bar::GAP;
                }
                if let (Some(count), Some(galley)) = (&button.count, laid.count) {
                    paint_badge(ui, at, count.problem, galley);
                }
            }
            (_, true) => {
                icon(rect.min + vec2(30.0, 15.0));
                let at = pos2(rect.center().x, rect.top() + 35.0);
                let font = FontId::proportional(text::CAPTION);
                ui.painter()
                    .text(at, Align2::CENTER_CENTER, &button.title, font, ink);
            }
            (_, false) => icon(rect.center()),
        }
        let shown = button.news.filter(|news| {
            // Its name says it at the bottom, where a dot stands only for what runs.
            self.side != Side::Bottom || *news != News::Changed
        });
        if let Some(news) = shown {
            let at = match self.side {
                Side::Bottom if self.labels => {
                    vec2(rect.width() - 10.0 - bar::DOT / 2.0, rect.height() / 2.0)
                }
                Side::Bottom => vec2(control::ICON + 9.0, 7.0),
                _ if self.labels => vec2(41.5, 8.5),
                _ => vec2(31.5, 10.5),
            };
            let color = match news {
                News::Changed => pal().amber,
                News::Running => pal().accent,
                News::Failed => pal().error,
            };
            ui.painter()
                .circle_filled(rect.min + at, bar::DOT / 2.0, color);
        }
        if button.lit {
            ui.painter().rect_filled(self.mark(rect), 1.0, pal().accent);
        }
        focus_ring_in(ui, response, rect.shrink(1.0), radius::SMALL);
    }

    /// The line of an open button: at the edge of the window, and at the bottom towards the panel.
    fn mark(&self, rect: Rect) -> Rect {
        match self.side {
            Side::Left => {
                let line = rect.shrink2(vec2(0.0, 8.0));
                line.with_max_x(line.left() + bar::MARK)
            }
            Side::Right => {
                let line = rect.shrink2(vec2(0.0, 8.0));
                line.with_min_x(line.right() - bar::MARK)
            }
            Side::Bottom => {
                let line = rect.shrink2(vec2(if self.labels { 8.0 } else { 6.0 }, 0.0));
                line.with_max_y(line.top() + bar::MARK)
            }
        }
    }
}

struct Laid {
    title: Option<Arc<Galley>>,
    count: Option<Arc<Galley>>,
    /// Before the icon.
    left: f32,
    width: f32,
}

fn describe<T>(ui: &Ui, response: &Response, button: &BarButton<T>) {
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, button.spoken()));
    if let Some((open, panel)) = button.panel {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_expanded(open);
            if open {
                node.push_controlled(panel.accesskit_id());
            }
            node.add_action(Action::ShowContextMenu);
        });
    }
    Roving::describe(ui, response);
}

fn asks_for_menu(ui: &Ui, response: &Response) -> bool {
    let keys = response.has_focus()
        && ui.input_mut(|input| {
            input.consume_key(Modifiers::SHIFT, Key::F10)
                || input.consume_key(Modifiers::NONE, Key::Menu)
        });
    let asked = Action::ShowContextMenu;
    keys || ui.input(|input| input.has_accesskit_action_request(response.id, asked))
}

fn badge_width(count: &Galley) -> f32 {
    (count.size().x + 10.0).max(bar::BADGE.x)
}

/// The number, from `at` to the right.
fn paint_badge(ui: &Ui, at: Pos2, problem: bool, count: Arc<Galley>) {
    let size = vec2(badge_width(&count), bar::BADGE.y);
    let pill = Rect::from_min_size(at - vec2(0.0, size.y / 2.0), size);
    let fill = if problem { pal().error } else { pal().amber };
    ui.painter().rect_filled(pill, size.y / 2.0, fill);
    let at = pill.center() - count.size() / 2.0;
    ui.painter().galley(at, count, pal().on_accent);
}

#[cfg(test)]
mod tests;
