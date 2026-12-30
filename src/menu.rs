//! The menus of the app: context menus, and the menus of buttons and fields.
//!
//! The menus of the title bar have rows with more on them, in `ui/menu_list.rs`. Their window,
//! captions and separators are the ones from here.

use crate::button::{IconButton, focus_ring_in};
use crate::pal;
use crate::theme::{control, menu as size, radius, row, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::ui::parts;
use egui::accesskit::HasPopup;
use egui::containers::menu::{MenuState, SubMenu, menu_style};
use egui::{
    Color32, FontId, Frame, Galley, InnerResponse, Key, Popup, Rect, Response, Role, Sense, Stroke,
    Style, TextFormat, Ui, Vec2, Widget, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

/// Between the parts of an entry.
const APART: f32 = 10.0;

/// The menu below `opener`, which a click on it opens and closes.
#[expect(clippy::disallowed_methods, reason = "this is the shared menu")]
pub(crate) fn below(opener: &Response) -> Popup<'_> {
    give_focus_back(opener);
    Popup::menu(opener).style(style).gap(size::GAP)
}

/// The menu of `target`, which a click with the right button on it opens at the pointer.
#[expect(clippy::disallowed_methods, reason = "this is the shared menu")]
pub(crate) fn context(target: &Response) -> Popup<'_> {
    give_focus_back(target);
    Popup::context_menu(target).style(style)
}

/// Escape closes the menu of `opener`, and the focus that was in it goes to where it came from.
fn give_focus_back(opener: &Response) {
    let ctx = &opener.ctx;
    let menu = Popup::default_response_id(opener);
    if !Popup::is_id_open(ctx, menu) {
        return;
    }
    let state = menu.with("focus-inside");
    if ctx.input(|input| input.key_pressed(Key::Escape)) {
        // The focus is already gone by now.
        if ctx.data_mut(|data| data.remove_temp::<bool>(state)) == Some(true) {
            ctx.memory_mut(|memory| memory.request_focus(opener.id));
        }
        return;
    }
    let focused = ctx.memory(egui::Memory::focused);
    let focused = focused.and_then(|id| ctx.read_response(id));
    let inside = focused.is_some_and(|focused| focused.layer_id != opener.layer_id);
    ctx.data_mut(|data| data.insert_temp(state, inside));
}

/// The window of a menu. A menu that `below` and `context` do not open sets it itself.
pub(crate) fn frame(style: &Style) -> Frame {
    // The line around the menu is a part of the inset.
    Frame::popup(style).inner_margin(size::INSET - 1.0)
}

/// What a window with entries sets for them. The menus beside it take it over.
pub(crate) fn style(style: &mut Style) {
    menu_style(style);
    style.spacing.menu_margin = frame(style).inner_margin;
    style.spacing.item_spacing.y = 0.0;
}

/// An entry that does something.
pub(crate) fn item(ui: &mut Ui, label: impl Into<String>) -> Response {
    ui.add(Item::new(label))
}

/// Like [`item`]. It is always there, but cannot always be chosen.
pub(crate) fn item_if(ui: &mut Ui, enabled: bool, label: impl Into<String>) -> Response {
    ui.add_enabled(enabled, Item::new(label))
}

/// One of several values, of which the current one has a tick.
pub(crate) fn choice(ui: &mut Ui, current: bool, label: impl Into<String>) -> Response {
    ui.add(Item::new(label).one_of(current))
}

/// Like [`choice`], with a second line that explains the value. True when it was pressed.
pub(crate) fn explained(ui: &mut Ui, label: &str, below: &str, current: bool) -> bool {
    let item = Item::new(label).below(below).one_of(current);
    ui.add(item).clicked()
}

/// An option that is on or off. True when it was pressed, which changed `on`.
pub(crate) fn option(ui: &mut Ui, on: &mut bool, label: impl Into<String>) -> bool {
    let clicked = ui.add(Item::new(label).option(*on)).clicked();
    *on ^= clicked;
    clicked
}

/// An entry that opens a menu beside it.
pub(crate) fn submenu<R>(
    ui: &mut Ui,
    item: impl Into<Item>,
    entries: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<Option<R>> {
    let mut item = item.into();
    item.opens = true;
    let response = ui.add(item);
    let shown = SubMenu::new().show(ui, &response, entries);
    InnerResponse::new(shown.map(|shown| shown.inner), response)
}

/// A line between two groups of entries.
pub(crate) fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(room(ui), size::SEPARATOR), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(size::SEPARATOR_SIDE),
        rect.center().y,
        Stroke::new(1.0_f32, pal().line),
    );
}

/// The name of the group of entries below it.
pub(crate) fn caption(ui: &mut Ui, title: &str) {
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().muted);
    let widest = widest(ui) - 2.0 * size::END;
    let shown = parts::text(ui, &title.to_uppercase(), format, widest);
    let width = room(ui).max(shown.size().x + 2.0 * size::END);
    let (rect, response) = ui.allocate_exact_size(vec2(width, size::CAPTION), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, title));
    parts::paint_text(ui, &shown, rect.left() + size::END, rect.center().y);
}

/// The width that is there. The menu is measured first, and takes the width of its entries.
fn room(ui: &Ui) -> f32 {
    if ui.is_sizing_pass() {
        size::NARROWEST - 2.0 * size::INSET
    } else {
        ui.available_width()
    }
}

/// How wide an entry can be. A menu with a width of its own can be wider than others.
fn widest(ui: &Ui) -> f32 {
    room(ui).max(size::WIDEST - 2.0 * size::INSET)
}

/// Whether an entry stands for a value, and that is the chosen one.
#[derive(Clone, Copy)]
enum Mark {
    /// One of several.
    One(bool),
    /// An option on its own.
    Option(bool),
}

/// How much an entry stands out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Plain,
    Strong,
    Danger,
}

/// An entry of a menu. The builder methods add what it shows.
#[must_use = "an entry is only shown when it is added to a `Ui`"]
pub(crate) struct Item {
    label: String,
    icon: Option<MenuIcon>,
    note: Option<String>,
    below: Option<String>,
    shortcut: Option<String>,
    mark: Option<Mark>,
    /// Why it cannot be chosen now.
    off: Option<String>,
    tone: Tone,
    highlighted: bool,
    opens: bool,
    /// What is kept free at the end for a button.
    end: f32,
}

impl<T: Into<String>> From<T> for Item {
    fn from(label: T) -> Self {
        Self::new(label)
    }
}

impl Item {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            note: None,
            below: None,
            shortcut: None,
            mark: None,
            off: None,
            tone: Tone::Plain,
            highlighted: false,
            opens: false,
            end: 0.0,
        }
    }

    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A muted text after the label, such as how many files it is about.
    pub(crate) fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into()).filter(|note| !note.is_empty());
        self
    }

    /// A second line that explains the entry, which makes it higher.
    pub(crate) fn below(mut self, below: impl Into<String>) -> Self {
        self.below = Some(below.into()).filter(|below| !below.is_empty());
        self
    }

    /// The keys that do the same, as [`egui::Context::format_shortcut`] writes them.
    pub(crate) fn shortcut(mut self, keys: impl Into<String>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// One of several values. The `current` one has a tick.
    pub(crate) fn one_of(mut self, current: bool) -> Self {
        self.mark = Some(Mark::One(current));
        self
    }

    /// An option, which has a tick while it is on.
    pub(crate) fn option(mut self, on: bool) -> Self {
        self.mark = Some(Mark::Option(on));
        self
    }

    /// It destroys something.
    pub(crate) fn danger(mut self) -> Self {
        self.tone = Tone::Danger;
        self
    }

    /// It stands out from the others, such as the fix that is meant in most cases.
    pub(crate) fn strong(mut self, strong: bool) -> Self {
        if strong {
            self.tone = Tone::Strong;
        }
        self
    }

    /// The keys choose this entry while the focus stays elsewhere, such as in the editor.
    pub(crate) fn highlighted(mut self, highlighted: bool) -> Self {
        self.highlighted = highlighted;
        self
    }

    /// It cannot be chosen when there is a reason, which its tooltip then says.
    pub(crate) fn unless(mut self, why: Option<String>) -> Self {
        self.off = why;
        self
    }

    /// Shows it. True when it was chosen, and then the menu closes.
    pub(crate) fn chosen(self, ui: &mut Ui) -> bool {
        let clicked = ui.add(self).clicked();
        if clicked {
            ui.close();
        }
        clicked
    }

    /// Shows it with a button at its end, which does something else with the same thing. Gives
    /// the response of the entry and of the button.
    pub(crate) fn with_button(mut self, ui: &mut Ui, button: IconButton) -> (Response, Response) {
        self.end = control::ROW + 2.0;
        let response = ui.add(self);
        let rect = response.rect;
        let middle = pos2(rect.right() - 2.0 - control::ROW / 2.0, rect.center().y);
        let place = Rect::from_center_size(middle, Vec2::splat(control::ROW));
        let button = button.row().show_at(ui, response.id.with("button"), place);
        (response, button)
    }

    fn role(&self) -> (Role, Option<bool>) {
        match self.mark {
            Some(Mark::One(on)) => (Role::MenuItemRadio, Some(on)),
            Some(Mark::Option(on)) => (Role::MenuItemCheckBox, Some(on)),
            None => (Role::MenuItem, None),
        }
    }

    fn describe(&self, ui: &Ui, response: &Response, open: bool) {
        let (role, on) = self.role();
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(role, ui.is_enabled(), &self.label);
            info.selected = on;
            info
        });
        ui.ctx().accesskit_node_builder(response.id, |node| {
            if let Some(keys) = &self.shortcut {
                node.set_keyboard_shortcut(keys.as_str());
            }
            if self.opens {
                node.set_has_popup(HasPopup::Menu);
                node.set_expanded(open);
            }
            let more = [self.note.as_deref(), self.below.as_deref()];
            let more: Vec<_> = more.into_iter().flatten().collect();
            if !more.is_empty() {
                node.set_description(more.join(", "));
            }
        });
    }

    /// Lays out the texts in at most `room`, which is what the menu has at first.
    fn texts(&self, ui: &Ui, ink: Color32, room: f32) -> Texts {
        let small = |content: &str, size: f32, width: f32| {
            let format = TextFormat::simple(FontId::proportional(size), pal().muted);
            parts::text(ui, content, format, width)
        };
        let end = size::END + self.end;
        let shortcut = self.shortcut.as_ref();
        let shortcut = shortcut.map(|keys| small(keys, text::SMALL, f32::INFINITY));
        let after = if self.opens {
            size::ARROW + APART
        } else {
            shortcut
                .as_ref()
                .map_or(0.0, |keys| keys.size().x + 2.0 * APART)
        };
        let room = room - size::TEXT - after - end;
        let format = if self.tone == Tone::Strong {
            text::weighted(text::BODY, text::SEMIBOLD, ink)
        } else {
            TextFormat::simple(FontId::proportional(text::BODY), ink)
        };
        let label = parts::text(ui, &self.label, format, room);
        let left = room - label.size().x - APART;
        let note = self.note.as_ref().filter(|_| left > 20.0);
        let note = note.map(|note| small(note, text::SMALL, left));
        let below = self.below.as_ref();
        let below = below.map(|below| small(below, text::CAPTION, room));
        let line = label.size().x + note.as_ref().map_or(0.0, |note| APART + note.size().x);
        let widest = below
            .as_ref()
            .map_or(line, |below| line.max(below.size().x));
        let cut = label.elided || below.as_ref().is_some_and(|below| below.elided);
        let widest = if cut { room } else { widest };
        Texts {
            width: size::TEXT + widest + after + end,
            label,
            note,
            below,
            shortcut,
        }
    }
}

/// The texts of an entry, and how wide it has to be for them.
struct Texts {
    width: f32,
    label: Arc<Galley>,
    note: Option<Arc<Galley>>,
    below: Option<Arc<Galley>>,
    shortcut: Option<Arc<Galley>>,
}

impl Texts {
    fn paint(&self, ui: &Ui, rect: Rect, end: f32) {
        let left = rect.left() + size::TEXT;
        let middle = rect.center().y;
        let line = if self.below.is_some() {
            middle - 8.0
        } else {
            middle
        };
        parts::paint_text(ui, &self.label, left, line);
        if let Some(note) = &self.note {
            parts::paint_text(ui, note, left + self.label.size().x + APART, line);
        }
        if let Some(below) = &self.below {
            parts::paint_text(ui, below, left, middle + 8.0);
        }
        if let Some(keys) = &self.shortcut {
            let left = rect.right() - size::END - end - keys.size().x;
            parts::paint_text(ui, keys, left, middle);
        }
    }
}

impl Item {
    fn draw(&self, ui: &mut Ui) -> Response {
        let widest = widest(ui);
        let height = if self.below.is_some() {
            row::TALL
        } else {
            size::ROW
        };
        // The color can only be known once the entry has its place.
        let natural = self.texts(ui, Color32::PLACEHOLDER, widest).width;
        let width = natural.max(room(ui));
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        let submenu = SubMenu::id_from_widget_id(response.id);
        let open =
            self.opens && MenuState::from_ui(ui, |state, _| state.open_item == Some(submenu));
        self.describe(ui, &response, open);
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let palette = pal();
        let under = ui.is_enabled() && (response.contains_pointer() || response.has_focus());
        let (fill, ink, icon) = if open {
            (palette.active, palette.active_ink, palette.active_ink)
        } else if self.tone == Tone::Danger {
            let fill = if under || self.highlighted {
                palette.hover
            } else {
                Color32::TRANSPARENT
            };
            (fill, palette.error, palette.error)
        } else if under || self.highlighted {
            (palette.hover, palette.ink, palette.ink)
        } else {
            (Color32::TRANSPARENT, palette.ink, palette.muted)
        };
        ui.painter().rect_filled(rect, radius::SMALL, fill);
        focus_ring_in(ui, &response, rect, radius::SMALL);
        let mark = match self.mark {
            Some(Mark::One(true) | Mark::Option(true)) => Some((MenuIcon::Check, palette.accent)),
            _ => self.icon.map(|shape| (shape, icon)),
        };
        if let Some((shape, color)) = mark {
            let middle = pos2(rect.left() + size::ICON, rect.center().y);
            let place = Rect::from_center_size(middle, Vec2::splat(control::ICON));
            menu_icons::paint(ui, place, shape, color);
        }
        let texts = self.texts(ui, ink, rect.width());
        texts.paint(ui, rect, self.end);
        if self.opens {
            let middle = pos2(rect.right() - 15.0, rect.center().y);
            let place = Rect::from_center_size(middle, Vec2::splat(size::ARROW));
            menu_icons::paint(ui, place, MenuIcon::ChevronRight, icon);
        }
        if texts.label.elided {
            return response.on_hover_text(&self.label);
        }
        response
    }
}

impl Widget for Item {
    fn ui(self, ui: &mut Ui) -> Response {
        match &self.off {
            Some(why) => ui
                .add_enabled(false, |ui: &mut Ui| self.draw(ui))
                .on_disabled_hover_text(why),
            None => self.draw(ui),
        }
    }
}

#[cfg(test)]
mod tests;
