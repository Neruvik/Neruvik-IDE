//! What stands above a response: its state in the header of the panel, the menu there, and one
//! row with the pages, the address and the actions. The response of a request, a stream and a
//! WebSocket session have the same rows, so that the rest of the panel is for the body.

use super::{response_body, tabs::Tab, view, view::RowAction};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, IconButton};
use crate::chrome::cut_text;
use crate::menu::{self, Item};
use crate::theme::{control, tab, text};
use crate::tool_windows::Panel;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Dock, Ui, pal};
use egui::{FontId, Rect, Sense, pos2, vec2};

/// The least room in the header for the state. In less it has a row of its own.
const LEAST: f32 = 150.0;
/// Below this width a button with an icon leaves its text out.
const NARROW: f32 = 760.0;
/// The space between two buttons of the row.
const GAP: f32 = 2.0;
/// The space after the last button of the row.
const END: f32 = 8.0;

/// The state of the response in a few words, such as `200 OK`, and what follows it.
pub(super) struct Facts {
    pub(super) lead: String,
    pub(super) tone: Tone,
    pub(super) more: Vec<String>,
}

impl Facts {
    /// Paints it in `room`; what does not fit is cut, and the tooltip has all of it.
    fn paint(self, ui: &Ui, room: Rect) {
        let mut all = vec![self.lead.as_str()];
        all.extend(self.more.iter().map(String::as_str));
        let all = all.join(" · ");
        let painter = ui.painter();
        let middle = room.center().y;
        let id = ui.scope_id().with("http-facts");
        let say = |index: usize, rect: Rect, text: &str| {
            let part = ui.interact(rect, id.with(index), Sense::hover());
            part.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
            part.on_hover_text(&all);
        };
        let badge = Badge::new(&self.lead, self.tone).widest(room.width());
        let badge = badge.lay_out(painter).paint(painter, room.left(), middle);
        say(0, badge, &self.lead);
        let mut left = badge.right() + 10.0;
        for (index, fact) in self.more.iter().enumerate() {
            let shown = if index == 0 {
                fact.clone()
            } else {
                format!(" · {fact}")
            };
            let free = room.right() - left;
            if free < 24.0 {
                break;
            }
            let font = FontId::proportional(text::SMALL);
            let galley = cut_text(ui, &shown, free, font, pal().muted);
            let at = pos2(left, middle - galley.size().y / 2.0);
            let rect = Rect::from_min_size(at, galley.size());
            painter.galley(at, galley, pal().muted);
            say(index + 1, rect, fact);
            left = rect.right();
        }
    }
}

/// What a button beside the pages does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Does {
    Row(RowAction),
    Stop,
    Close,
    Reconnect,
}

/// A button beside the pages.
pub(super) struct PageButton {
    does: Does,
    label: String,
    icon: Option<MenuIcon>,
    /// It has its text where there is room.
    texted: bool,
    primary: bool,
    enabled: bool,
}

impl PageButton {
    /// An action of its own, with its text in every width.
    pub(super) fn text(does: Does, label: impl Into<String>) -> Self {
        Self {
            does,
            label: label.into(),
            icon: None,
            texted: true,
            primary: false,
            enabled: true,
        }
    }

    pub(super) fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    pub(super) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn icon(does: RowAction, label: impl Into<String>, icon: MenuIcon) -> Self {
        Self {
            icon: Some(icon),
            texted: false,
            ..Self::text(Does::Row(does), label)
        }
    }

    /// The buttons of a body: open, search and copy it.
    pub(super) fn of_body(can_edit: bool, can_search: bool) -> Vec<Self> {
        let open = t!("http.response.open_editor");
        let open = Self::icon(RowAction::OpenInEditor, open, MenuIcon::OpenElsewhere);
        let mut buttons = vec![
            Self {
                texted: true,
                ..open
            }
            .enabled(can_edit),
        ];
        if can_search {
            let find = t!("http.response.find");
            buttons.push(Self::icon(RowAction::Search, find, MenuIcon::Search));
        }
        let copy = t!("common.copy");
        buttons.push(Self::icon(RowAction::CopyBody, copy, MenuIcon::Copy));
        buttons
    }

    fn control(&self, narrow: bool) -> Control {
        match self.icon {
            Some(icon) if narrow || !self.texted => {
                Control::Icon(IconButton::new(icon, &self.label).enabled(self.enabled))
            }
            _ => {
                let button = if self.primary {
                    ActionButton::primary(&self.label)
                } else if self.icon.is_some() {
                    ActionButton::quiet(&self.label)
                } else {
                    ActionButton::secondary(&self.label)
                };
                Control::Text(button.toolbar().enabled(self.enabled))
            }
        }
    }
}

enum Control {
    Icon(IconButton),
    Text(ActionButton),
}

impl Control {
    fn width(&self, ui: &Ui) -> f32 {
        match self {
            Self::Icon(_) => control::TOOLBAR,
            Self::Text(button) => button.width(ui).ceil(),
        }
    }
}

/// What the menu of the panel does.
#[derive(Clone, Copy)]
enum Entry {
    ShowFile,
    History,
    CopyUrl,
}

impl App {
    /// Whether the panel shows the list of a run, or is about to change the response.
    fn http_in_list(&self) -> bool {
        let batch = self.http.batch.as_ref();
        batch.is_some_and(|batch| batch.multi && batch.opened.is_none_or(|_| !batch.is_shown()))
    }

    fn http_facts(&self) -> Option<Facts> {
        if self.http_in_list() {
            return None;
        }
        if let Some(view) = &self.http.socket {
            return Some(super::socket_view::state_of(view, self.http.sent.is_some()));
        }
        if let Some(view) = &self.http.stream {
            return Some(super::stream_view::state_of(view));
        }
        view::parse(&self.http.result).state()
    }

    /// Paints the state of the response in the header of the panel, in what the tabs and the
    /// buttons leave of it.
    pub(crate) fn http_facts_in_header(&mut self, ui: &Ui, room: Rect) {
        let room = room
            .with_min_x(room.left() + tab::PADDING)
            .with_max_x(room.right() - tab::PADDING);
        if room.width() < LEAST {
            return;
        }
        if let Some(facts) = self.http_facts() {
            facts.paint(ui, room);
            self.http.facts_shown = true;
        }
    }

    /// The state in a row of its own, when the header had no room for it.
    pub(super) fn http_facts_row(&mut self, ui: &mut Ui) {
        if std::mem::take(&mut self.http.facts_shown) {
            return;
        }
        if let Some(facts) = self.http_facts() {
            let size = vec2(ui.available_width(), control::TOOLBAR);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            facts.paint(ui, rect.shrink2(vec2(view::ROW_INDENT, 0.0)));
        }
    }

    /// From the right: hide, the menu with what is done rarely with a response, and maximize.
    pub(crate) fn http_buttons(&mut self, ui: &mut Ui) {
        let shown = !self.http_in_list();
        let entries = [
            (
                Entry::ShowFile,
                t!("http.response.show_file"),
                MenuIcon::Folder,
                shown && self.http.response.info.is_some(),
            ),
            (
                Entry::History,
                t!("http.response.in_history"),
                MenuIcon::History,
                shown && self.http.history_file.is_some(),
            ),
            (
                Entry::CopyUrl,
                t!("http.request.copy_url"),
                MenuIcon::Copy,
                shown && self.http.sent.is_some(),
            ),
        ];
        let panel = Panel::Dock(Dock::Http);
        let mut picked = None;
        self.panel_buttons_with(ui, panel, &t!("dock.hide_tooltip"), |ui| {
            for (entry, label, icon, enabled) in entries {
                let item = Item::new(label).icon(icon);
                if ui.add_enabled(enabled, item).clicked() {
                    picked = Some(entry);
                    ui.close();
                }
            }
            menu::separator(ui);
        });
        self.maximize_at_bottom(ui, panel);
        match picked {
            Some(Entry::ShowFile) => {
                if let Some(info) = self.http.response.info.clone() {
                    self.apply_card(Some(response_body::Card::Reveal), &info);
                }
            }
            Some(Entry::History) => self.show_response_in_history(),
            Some(Entry::CopyUrl) => {
                if let Some(sent) = &self.http.sent {
                    ui.ctx().copy_text(sent.url.clone());
                }
            }
            None => {}
        }
    }

    fn show_response_in_history(&mut self) {
        let root = self.workspace.as_ref().map(crate::Workspace::root);
        let Some((root, file)) = root.zip(self.http.history_file.as_ref()) else {
            return;
        };
        let entry = root.join(file);
        if let Some(sent) = self.http.sent.clone() {
            self.open_http_history_of(&sent.origin, Some(entry));
        } else {
            self.open_tab(&file.clone());
        }
    }

    /// The pages of the response with the address and the buttons beside them, in one row. Gives
    /// the page for [`crate::tabs::panel`], and what was pressed. `scripts` adds the pages of the
    /// scripts that ran.
    pub(super) fn http_pages(
        &mut self,
        ui: &mut Ui,
        headers: usize,
        scripts: bool,
        buttons: &[PageButton],
    ) -> (egui::Id, Option<Does>) {
        let narrow = ui.available_width() < NARROW;
        let controls: Vec<_> = buttons
            .iter()
            .map(|button| {
                let control = button.control(narrow);
                (button.does, control.width(ui), control)
            })
            .collect();
        let room: f32 = controls.iter().map(|(_, width, _)| width + GAP).sum();
        let (strip, room) = self.http_page_tabs(ui, headers, scripts, room + END);
        let middle = strip.rest.center().y;
        let mut left = room.right();
        let mut pressed = None;
        for (index, (does, width, control)) in controls.into_iter().enumerate() {
            let center = pos2(left + width / 2.0, middle);
            let place = Rect::from_center_size(center, vec2(width, control::TOOLBAR));
            let id = ui.scope_id().with(("http-page-button", index));
            let response = match control {
                Control::Icon(button) => button.show_at(ui, id, place),
                Control::Text(button) => button.show_at(ui, id, place),
            };
            if response.clicked() {
                pressed = Some(does);
            }
            left += width + GAP;
        }
        self.request_between(ui, room.with_max_x(room.right() - tab::PADDING));
        (strip.selected, pressed)
    }

    /// The headers of the response as they came, one below the other.
    pub(super) fn headers_tab(ui: &mut Ui, headers: &[(String, String)]) {
        egui::ScrollArea::both()
            .id_salt("http-response-header-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(8.0);
                view::header_lines(ui, headers);
            });
    }

    /// Does what was pressed beside the pages of a response whose text is `text`.
    pub(super) fn http_does(&mut self, ctx: &egui::Context, does: Option<Does>, text: &str) {
        match does {
            Some(Does::Row(action)) => self.apply_row_action(ctx, action, &view::parse(text)),
            Some(Does::Stop | Does::Close) => self.stop_http_stream(),
            Some(Does::Reconnect) => self.reconnect_http_socket(ctx),
            None => {}
        }
    }

    /// Whether the page that is chosen is there. Else the response is shown.
    pub(super) fn settle_page(&mut self, there: &[Tab]) {
        if !there.contains(&self.http.tab) {
            self.http.tab = Tab::Response;
        }
    }
}
