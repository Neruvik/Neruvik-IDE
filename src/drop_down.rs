//! A drop-down: a field that shows the chosen option and opens a list with all of them.
//!
//! The focus stays on the field, or on the search of a long list, and the arrows only highlight
//! an option. So Escape closes the list and keeps the value.

use std::hash::Hash;

use egui::accesskit::HasPopup;
use egui::{
    Align2, Color32, Event, EventFilter, FontId, Frame, Id, Key, Modifiers, Popup,
    PopupCloseBehavior, Rect, Response, Role, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use crate::button::{focus_ring_in, paint_spinner};
pub(crate) use crate::choice::Choice;
use crate::pal;
use crate::theme::{control, field, list, menu, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

/// How long letters that are typed one after another count as the begin of one option.
const TYPING: f64 = 1.0;
/// The narrowest a field gets on its own.
const NARROWEST: f32 = 72.0;
/// The widest a field gets on its own.
const WIDEST: f32 = 280.0;

/// The height of a line between two options.
const SEPARATOR: f32 = 2.0 * list::INSET + 1.0;

/// What [`DropDown::draw`] gives back.
pub(crate) struct Drawn<T> {
    /// The option that was just chosen, which can be the one that already was.
    pub(crate) picked: Option<T>,
    /// The field.
    pub(crate) response: Response,
}

#[must_use = "a drop-down is only drawn by `show`"]
pub(crate) struct DropDown<T> {
    name: String,
    options: Vec<Choice<T>>,
    salt: Option<Id>,
    shown: Option<String>,
    hint: String,
    note: Option<String>,
    icon: Option<(MenuIcon, Color32)>,
    width: Option<f32>,
    height: f32,
    invalid: bool,
    waits: bool,
    opens: bool,
}

/// What an open list remembers.
#[derive(Clone, Default)]
struct Open {
    /// The option that Enter chooses.
    at: Option<usize>,
    /// It has to come into sight.
    reveal: bool,
    query: String,
    typed: String,
    typed_at: f64,
}

impl<T: Clone + PartialEq> DropDown<T> {
    /// `name` says to a screen reader what is chosen.
    pub(crate) fn new(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<Choice<T>>>,
    ) -> Self {
        Self {
            name: name.into(),
            options: options.into_iter().map(Into::into).collect(),
            salt: None,
            shown: None,
            hint: String::new(),
            note: None,
            icon: None,
            width: None,
            height: control::HEIGHT,
            invalid: false,
            waits: false,
            opens: false,
        }
    }

    /// Tells apart drop-downs with the same name in one place, such as in the rows of a list.
    pub(crate) fn salt(mut self, salt: impl Hash + std::fmt::Debug) -> Self {
        self.salt = Some(Id::unique(("drop-down", salt)));
        self
    }

    /// What the field shows in place of the text of the chosen option.
    pub(crate) fn shown(mut self, shown: impl Into<String>) -> Self {
        self.shown = Some(shown.into());
        self
    }

    /// What the field shows while the value is none of the options.
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    /// Says something above the options, such as why there are none.
    pub(crate) fn note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
    }

    /// An icon in front of the chosen option.
    pub(crate) fn icon(mut self, icon: MenuIcon, tint: Color32) -> Self {
        self.icon = Some((icon, tint));
        self
    }

    /// Without it the field is as wide as its longest option.
    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// The height of toolbars.
    pub(crate) fn toolbar(mut self) -> Self {
        self.height = control::TOOLBAR;
        self
    }

    /// The value is not accepted.
    pub(crate) fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// The options are on their way: something turns in place of the chevron.
    pub(crate) fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    /// Opens the list now, for something else that asks for a choice.
    pub(crate) fn open(mut self, open: bool) -> Self {
        self.opens = open;
        self
    }

    /// Draws it, and sets `value` to what was chosen. True when that is something else than before.
    pub(crate) fn show(self, ui: &mut Ui, value: &mut T) -> bool {
        let picked = self.draw(ui, value).picked;
        let picked = picked.filter(|picked| picked != value);
        let changed = picked.is_some();
        if let Some(picked) = picked {
            *value = picked;
        }
        changed
    }

    /// Draws it, and leaves it to the caller what a choice does.
    pub(crate) fn draw(self, ui: &mut Ui, value: &T) -> Drawn<T> {
        let chosen = self.options.iter().position(|one| one.value == *value);
        let id = ui.scope_id().with(("drop-down", &self.name, self.salt));
        let keys = Keys::of(ui, id, self.searches());
        let room = ui.available_width();
        let width = self.width.unwrap_or_else(|| self.natural(ui).min(room));
        let shown = self.shown.clone();
        let shown = shown.or_else(|| chosen.map(|at| self.options[at].text.clone()));
        let look = Look {
            name: &self.name,
            shown: shown.as_deref(),
            hint: &self.hint,
            icon: self.icon,
            size: vec2(width, self.height),
            invalid: self.invalid,
            waits: self.waits,
            popup: HasPopup::Listbox,
        };
        let response = look.draw(ui, id);
        if self.opens {
            Popup::open_id(ui.ctx(), id.with("list"));
            response.request_focus();
        }
        let picked = List {
            id,
            anchor: response.rect,
            name: &self.name,
            options: &self.options,
            chosen,
            note: self.note.as_deref(),
            searches: self.searches(),
        }
        .show(ui, &keys);
        Drawn {
            picked: picked.map(|at| self.options[at].value.clone()),
            response,
        }
    }

    fn searches(&self) -> bool {
        self.options.len() >= list::MANY
    }

    /// As wide as the longest option needs.
    fn natural(&self, ui: &Ui) -> f32 {
        let left = if self.icon.is_some() {
            field::TEXT_AFTER_ICON
        } else {
            field::PADDING
        };
        let texts = self.options.iter().map(|one| one.text.as_str());
        let texts = texts.chain(self.shown.as_deref()).chain([&*self.hint]);
        let widest = texts.map(|text| measure(ui, text)).fold(0.0, f32::max);
        (widest + left + field::END).ceil().clamp(NARROWEST, WIDEST)
    }
}

/// A field that opens a menu with a layout of its own, where the options are more than one text.
pub(crate) struct MenuField<'a> {
    /// Says to a screen reader what is chosen.
    pub(crate) name: &'a str,
    pub(crate) shown: &'a str,
    pub(crate) width: f32,
}

impl MenuField<'_> {
    /// How wide the field has to be for this text.
    pub(crate) fn wide(ui: &Ui, shown: &str) -> f32 {
        (measure(ui, shown) + field::PADDING + field::END).ceil()
    }

    /// Draws it with the height of toolbars. A click in the menu closes it.
    pub(crate) fn show(self, ui: &mut Ui, menu: impl FnOnce(&mut Ui)) -> Response {
        let id = ui.scope_id().with(("menu-field", self.name));
        let popup = id.with("list");
        let look = Look {
            name: self.name,
            shown: Some(self.shown),
            hint: "",
            icon: None,
            size: vec2(self.width, control::TOOLBAR),
            invalid: false,
            waits: false,
            popup: HasPopup::Menu,
        };
        let response = look.draw(ui, id);
        Popup::from_response(&response)
            .open_memory(None)
            .id(popup)
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(crate::menu::style)
            .gap(menu::GAP)
            .width(self.width)
            .close_behavior(PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                // The menu can be wider, since the field can be narrow.
                ui.set_min_width(self.width - 2.0 * menu::INSET);
                ScrollArea::vertical()
                    .max_height(menu::TALLEST)
                    .min_scrolled_height(menu::TALLEST)
                    .show(ui, menu);
            });
        response
    }
}

/// The options of a [`crate::text_field::TextField`] that can also be typed in, with a button at
/// its end that opens them. The field leaves the room for it with `end(theme::field::END)`.
#[must_use = "the options are only drawn by `show`"]
pub(crate) struct Suggestions<'a> {
    name: &'a str,
    options: &'a [Choice<String>],
    note: Option<&'a str>,
    waits: bool,
}

impl<'a> Suggestions<'a> {
    /// `name` is what a screen reader says for the button.
    pub(crate) fn new(name: &'a str, options: &'a [Choice<String>]) -> Self {
        Self {
            name,
            options,
            note: None,
            waits: false,
        }
    }

    /// Says something above the options, such as why there are none.
    pub(crate) fn note(mut self, note: Option<&'a str>) -> Self {
        self.note = note;
        self
    }

    /// The options are on their way.
    pub(crate) fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    /// Draws the button into `field`. The option that was chosen just now.
    pub(crate) fn show(self, ui: &mut Ui, field: &Response, value: &str) -> Option<String> {
        let id = field.id.with("suggestions");
        let searches = self.options.len() >= list::MANY;
        let keys = Keys::of(ui, id, searches);
        let rect = Rect::from_min_max(
            pos2(field.rect.right() - field::END, field.rect.top()),
            field.rect.max,
        );
        let response = ui.interact(rect, id, Sense::click());
        let open = press(ui, &response);
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, self.name));
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_has_popup(HasPopup::Listbox);
            node.set_expanded(open);
        });
        let center = pos2(field.rect.right() - field::CHEVRON, rect.center().y);
        let ink = if response.hovered() || open {
            pal().ink
        } else {
            pal().muted
        };
        paint_end(ui, center, self.waits, ink);
        let ring = Rect::from_center_size(center, Vec2::splat(control::ROW));
        focus_ring_in(ui, &response, ring, radius::SMALL);
        let list = List {
            id,
            anchor: field.rect,
            name: self.name,
            options: self.options,
            chosen: self.options.iter().position(|one| one.value == value),
            note: self.note,
            searches,
        };
        let picked = list.show(ui, &keys)?;
        Some(self.options[picked].value.clone())
    }
}

/// The chevron, or something that turns while the options are on their way.
fn paint_end(ui: &Ui, center: egui::Pos2, waits: bool, ink: Color32) {
    if waits {
        paint_spinner(ui, center, pal().muted);
    } else {
        let place = square(center, control::ICON);
        menu_icons::paint(ui, place, MenuIcon::ChevronDown, ink);
    }
}

/// What a click on something that opens a list does. True when the list is open.
fn press(ui: &Ui, response: &Response) -> bool {
    let popup = response.id.with("list");
    if response.clicked() {
        Popup::toggle_id(ui.ctx(), popup);
        // The arrows work after a click too.
        response.request_focus();
    }
    let open = Popup::is_id_open(ui.ctx(), popup);
    if response.has_focus() {
        let filter = EventFilter {
            vertical_arrows: true,
            escape: open,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
    }
    open
}

fn measure(ui: &Ui, text: &str) -> f32 {
    let font = FontId::proportional(text::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    galley.size().x
}

/// The field of a drop-down.
struct Look<'a> {
    name: &'a str,
    /// Nothing is chosen without it.
    shown: Option<&'a str>,
    hint: &'a str,
    icon: Option<(MenuIcon, Color32)>,
    size: Vec2,
    invalid: bool,
    waits: bool,
    popup: HasPopup,
}

impl Look<'_> {
    /// Draws the field. A click opens or closes its popup.
    fn draw(&self, ui: &mut Ui, id: Id) -> Response {
        let (rect, _) = ui.allocate_exact_size(self.size, Sense::hover());
        let response = ui.interact(rect, id, Sense::click());
        let open = press(ui, &response);
        self.describe(ui, &response, open);
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let line = if self.invalid {
            pal().error
        } else if response.hovered() {
            pal().accent_line
        } else {
            pal().line
        };
        let line = Stroke::new(1.0_f32, line);
        ui.painter()
            .rect(rect, radius::CONTROL, pal().card, line, StrokeKind::Inside);
        let mut left = rect.left() + field::PADDING;
        if let Some((icon, tint)) = self.icon {
            let at = pos2(rect.left() + field::ICON, rect.center().y);
            menu_icons::paint(ui, square(at, control::ICON), icon, tint);
            left = rect.left() + field::TEXT_AFTER_ICON;
        }
        let ink = if self.shown.is_some() {
            pal().ink
        } else {
            pal().muted
        };
        let words = self.shown.unwrap_or(self.hint);
        let room = rect.right() - field::END - left;
        paint_line(ui, words, pos2(left, rect.center().y), room, ink);
        let end = pos2(rect.right() - field::CHEVRON, rect.center().y);
        paint_end(ui, end, self.waits, pal().muted);
        let ring = rect.expand(1.0);
        if open {
            let stroke = Stroke::new(control::RING, pal().accent);
            ui.painter()
                .rect_stroke(ring, radius::CONTROL + 1, stroke, StrokeKind::Inside);
        } else {
            focus_ring_in(ui, &response, ring, radius::CONTROL + 1);
        }
        response
    }

    fn describe(&self, ui: &Ui, response: &Response, open: bool) {
        let enabled = ui.is_enabled();
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ComboBox, enabled, self.name);
            info.current_text_value = self.shown.map(str::to_owned);
            info
        });
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_has_popup(self.popup);
            node.set_expanded(open);
            if self.shown.is_none() && !self.hint.is_empty() {
                node.set_placeholder(self.hint);
            }
            if self.invalid {
                node.set_invalid(egui::accesskit::Invalid::True);
            }
        });
    }
}

fn square(center: egui::Pos2, side: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(side))
}

/// One line of text that ends with "…" where there is no room for it. True when it was cut.
fn paint_line(ui: &Ui, words: &str, left: egui::Pos2, room: f32, ink: Color32) -> bool {
    let font = FontId::proportional(text::BODY);
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.0));
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let cut = galley.elided;
    let place = Align2::LEFT_CENTER.anchor_size(left, galley.size());
    ui.painter().galley(place.min, galley, ink);
    cut
}

/// The keys that an open list got in this frame.
#[derive(Default)]
struct Keys {
    step: isize,
    /// To the first or the last option.
    end: Option<bool>,
    choose: bool,
    close: bool,
    /// Tab closes the list and goes on.
    leave: bool,
    letters: String,
}

impl Keys {
    /// The keys for the list of `field`. An arrow opens it.
    fn of(ui: &Ui, field: Id, searches: bool) -> Self {
        let popup = field.with("list");
        if Popup::is_id_open(ui.ctx(), popup) {
            return Self::of_list(ui, field, searches);
        }
        let arrow = |input: &mut egui::InputState| {
            [Key::ArrowDown, Key::ArrowUp]
                .iter()
                .any(|key| input.consume_key(Modifiers::NONE, *key))
        };
        let focused = ui.memory(|memory| memory.has_focus(field));
        if focused && ui.is_enabled() && ui.input_mut(arrow) {
            Popup::open_id(ui.ctx(), popup);
        }
        Self::default()
    }

    fn of_list(ui: &Ui, field: Id, searches: bool) -> Self {
        let search = search_id(field);
        let here = ui.memory(|memory| memory.has_focus(field) || memory.has_focus(search));
        // Escape takes the focus from the search before anything is drawn.
        let mut keys = Self {
            close: ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)),
            ..Self::default()
        };
        if !here {
            return keys;
        }
        ui.input_mut(|input| {
            keys.leave = input.key_pressed(Key::Tab);
            let mut count = |key| {
                let count = input.count_and_consume_key(Modifiers::NONE, key);
                isize::try_from(count).unwrap_or(0)
            };
            keys.step = count(Key::ArrowDown) - count(Key::ArrowUp);
            keys.choose = count(Key::Enter) > 0;
            if searches {
                return;
            }
            if count(Key::Home) > 0 {
                keys.end = Some(false);
            }
            if count(Key::End) > 0 {
                keys.end = Some(true);
            }
            for event in &input.events {
                if let Event::Text(text) = event {
                    keys.letters.push_str(text);
                }
            }
        });
        keys
    }
}

fn search_id(field: Id) -> Id {
    field.with("search")
}

/// The list below a field, while it is open.
struct List<'a, T> {
    /// The field. Its popup is `id.with("list")`.
    id: Id,
    anchor: Rect,
    name: &'a str,
    options: &'a [Choice<T>],
    chosen: Option<usize>,
    note: Option<&'a str>,
    searches: bool,
}

impl<T> List<'_, T> {
    /// Draws the list when it is open. The option that was chosen just now.
    fn show(self, ui: &mut Ui, keys: &Keys) -> Option<usize> {
        let popup = self.id.with("list");
        let state = self.id.with("open");
        if !Popup::is_id_open(ui.ctx(), popup) {
            ui.data_mut(|data| data.remove::<Open>(state));
            return None;
        }
        let mut open = ui
            .data(|data| data.get_temp::<Open>(state))
            .unwrap_or_else(|| Open {
                at: self.chosen,
                reveal: true,
                ..Open::default()
            });
        let mut close = keys.close || keys.leave;
        let mut picked = self.follow(&mut open, keys, ui.input(|input| input.time));
        let widest = self.options.iter().map(|one| measure(ui, &one.text));
        let widest = widest.fold(0.0, f32::max) + list::TEXT + 2.0 * list::INSET + field::PADDING;
        let field = self.anchor.width();
        let width = field.max(widest.ceil().min(list::WIDEST));
        let frame = Frame::popup(ui.style())
            .corner_radius(radius::CONTROL)
            // The line around the list is a part of the inset.
            .inner_margin(list::INSET - 1.0);
        let anchor = ui.interact(self.anchor, self.id.with("anchor"), Sense::hover());
        Popup::from_response(&anchor)
            .open_memory(None)
            .id(popup)
            .gap(list::GAP)
            .width(width)
            .frame(frame)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(width - 2.0 * list::INSET);
                ui.spacing_mut().item_spacing.y = 0.0;
                if self.searches && self.search(ui, &mut open.query) {
                    open.at = self.found(&open.query).first().copied();
                    open.reveal = true;
                }
                picked = self.body(ui, &mut open).or(picked);
            });
        close |= picked.is_some();
        if close {
            Popup::close_id(ui.ctx(), popup);
            if !keys.leave {
                ui.memory_mut(|memory| memory.request_focus(self.id));
            }
            ui.data_mut(|data| data.remove::<Open>(state));
            ui.ctx().request_repaint();
        } else {
            ui.data_mut(|data| data.insert_temp(state, open));
        }
        picked
    }

    /// The options that have the text of the search and can be chosen.
    fn found(&self, query: &str) -> Vec<usize> {
        let options = self.options.iter().enumerate();
        options
            .filter(|(_, one)| one.enabled && matches(&one.text, query))
            .map(|(at, _)| at)
            .collect()
    }

    /// Moves the highlight as the keys say. The option that Enter chose.
    fn follow(&self, open: &mut Open, keys: &Keys, now: f64) -> Option<usize> {
        let found = self.found(&open.query);
        let place = open
            .at
            .and_then(|at| found.iter().position(|one| *one == at));
        let last = found.len().checked_sub(1)?;
        let mut to = place;
        if keys.step != 0 {
            to = Some(match place {
                Some(place) => place.saturating_add_signed(keys.step).min(last),
                None if keys.step > 0 => 0,
                None => last,
            });
        }
        if let Some(end) = keys.end {
            to = Some(if end { last } else { 0 });
        }
        if !keys.letters.is_empty() {
            if now - open.typed_at > TYPING {
                open.typed.clear();
            }
            open.typed.push_str(&keys.letters.to_lowercase());
            open.typed_at = now;
            // The same letter again goes on to the next option. More letters can stay here.
            let first = usize::from(open.typed.chars().count() == 1);
            let start = place.map_or(0, |place| place + first);
            let begins = |place: &usize| {
                let text = &self.options[found[place % found.len()]].text;
                text.to_lowercase().starts_with(open.typed.trim_start())
            };
            let jump = (start..start + found.len()).find(begins);
            to = jump.map(|place| place % found.len()).or(to);
        }
        if to != place {
            open.at = to.map(|to| found[to]);
            open.reveal = true;
        }
        to.filter(|_| keys.choose).map(|to| found[to])
    }

    /// The search above the options. True when its text changed.
    fn search(&self, ui: &mut Ui, query: &mut String) -> bool {
        let inset = list::INSET;
        let size = vec2(ui.available_width(), list::SEARCH - inset + 1.0 + inset);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let rect = Rect::from_min_max(
            rect.min - vec2(inset, inset),
            pos2(rect.right() + inset, rect.bottom() - inset),
        );
        let bottom = rect.bottom() - 0.5;
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(rect.x_range(), bottom, line);
        let middle = rect.center().y;
        let icon = square(pos2(rect.left() + 21.0, middle), control::ICON);
        menu_icons::paint(ui, icon, MenuIcon::Search, pal().muted);
        let font = FontId::proportional(text::BODY);
        let high = ui.fonts_mut(|fonts| fonts.row_height(&font));
        let place = Rect::from_min_max(
            pos2(rect.left() + field::TEXT_AFTER_ICON, middle - high / 2.0),
            pos2(rect.right() - field::PADDING, middle + high / 2.0),
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "the search in the list has no frame"
        )]
        let edit = TextEdit::singleline(query)
            .id(search_id(self.id))
            .font(font)
            .frame(Frame::NONE)
            .hint_text(t!("common.search"))
            .min_size(vec2(0.0, high))
            .desired_width(place.width());
        let response = ui.put(place, edit);
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(t!("common.search").into_owned());
        });
        // The first frame of a popup is invisible and may drop the focus.
        if !ui.is_sizing_pass() && !response.has_focus() {
            response.request_focus();
        }
        response.changed()
    }

    fn body(&self, ui: &mut Ui, open: &mut Open) -> Option<usize> {
        if let Some(note) = self.note {
            quiet(ui, note);
        }
        let shown = |one: &Choice<T>| matches(&one.text, &open.query);
        let count = self.options.iter().filter(|one| shown(one)).count();
        if count == 0 {
            if self.note.is_none() {
                quiet(ui, &t!("common.nothing_found"));
            }
            return None;
        }
        let mut picked = None;
        // A popup keeps the room of its first frame, when there may have been fewer options.
        let lines = self.options.iter().filter(|one| one.apart && shown(one));
        let lines = lines.count() as f32 * SEPARATOR;
        let height = (count as f32 * list::ROW + lines).min(list::ROW * list::SEEN);
        ScrollArea::vertical()
            .id_salt(self.id.with("scroll"))
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                let builder = UiBuilder::new()
                    .scope_id(self.id.with("options"))
                    .accessibility_role(Role::ListBox);
                ui.scope_builder(builder, |ui| {
                    let options = ui.unique_id();
                    ui.ctx().accesskit_node_builder(options, |node| {
                        node.set_label(self.name);
                        node.set_size_of_set(count);
                    });
                    let mut place = 0;
                    for (at, one) in self.options.iter().enumerate() {
                        if !matches(&one.text, &open.query) {
                            continue;
                        }
                        if one.apart && place > 0 {
                            separator(ui);
                        }
                        let lit = open.at == Some(at);
                        let add = |ui: &mut Ui| self.option(ui, (at, place), one, lit);
                        let response = ui.add_enabled_ui(one.enabled, add).inner;
                        if lit && open.reveal {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            picked = Some(at);
                        }
                        place += 1;
                    }
                    let place = ui.min_rect();
                    let bounds = egui::accesskit::Rect {
                        x0: place.min.x.into(),
                        y0: place.min.y.into(),
                        x1: place.max.x.into(),
                        y1: place.max.y.into(),
                    };
                    ui.ctx()
                        .accesskit_node_builder(options, |node| node.set_bounds(bounds));
                    self.tell(ui, options, open.at);
                });
            });
        if !ui.is_sizing_pass() {
            open.reveal = false;
        }
        picked
    }

    /// Says to a screen reader which option is highlighted, since the focus is not on it.
    fn tell(&self, ui: &Ui, options: Id, at: Option<usize>) {
        let focus = if self.searches {
            search_id(self.id)
        } else {
            self.id
        };
        ui.ctx().accesskit_node_builder(focus, |node| {
            if let Some(at) = at {
                node.set_active_descendant(self.option_id(at).accesskit_id());
            }
            node.set_controls(vec![options.accesskit_id()]);
        });
    }

    fn option_id(&self, at: usize) -> Id {
        self.id.with(("option", at))
    }

    fn option(
        &self,
        ui: &mut Ui,
        (at, place): (usize, usize),
        one: &Choice<T>,
        lit: bool,
    ) -> Response {
        let size = vec2(ui.available_width(), list::ROW);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        // Tab passes it by: the focus is on the field or on the search.
        let response = ui.interact(rect, self.option_id(at), Sense::CLICK);
        let chosen = self.chosen == Some(at);
        let name = one.name.as_ref().unwrap_or(&one.text);
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::ListBoxOption, enabled, name));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_selected(chosen);
            node.set_position_in_set(place);
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let mut ink = pal().ink;
        if chosen {
            ui.painter().rect_filled(rect, radius::SMALL, pal().active);
            ink = pal().active_ink;
            let tick = square(pos2(rect.left() + list::TICK, rect.center().y), 14.0);
            menu_icons::paint(ui, tick, MenuIcon::Check, ink);
        } else if lit || response.hovered() {
            ui.painter().rect_filled(rect, radius::SMALL, pal().hover);
        }
        if lit {
            let line = Stroke::new(1.0_f32, pal().accent);
            ui.painter()
                .rect_stroke(rect, radius::SMALL, line, StrokeKind::Inside);
        }
        let left = pos2(rect.left() + list::TEXT, rect.center().y);
        let room = rect.right() - list::INSET - left.x;
        let cut = paint_line(ui, &one.text, left, room, ink);
        match &one.hint {
            Some(hint) => response.on_hover_text(hint).on_disabled_hover_text(hint),
            None if cut => response.on_hover_text(&one.text),
            None => response,
        }
    }
}

fn matches(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(&query.trim().to_lowercase())
}

fn separator(ui: &mut Ui) {
    let size = vec2(ui.available_width(), SEPARATOR);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter().hline(rect.x_range(), rect.center().y, line);
}

/// Something that the list says and that cannot be chosen.
fn quiet(ui: &mut Ui, words: &str) {
    let words = egui::RichText::new(words)
        .size(text::SMALL)
        .color(pal().muted);
    let margin = egui::Margin::symmetric(8, 5);
    Frame::new()
        .inner_margin(margin)
        .show(ui, |ui| ui.add(egui::Label::new(words).wrap()));
}

#[cfg(test)]
mod tests;
