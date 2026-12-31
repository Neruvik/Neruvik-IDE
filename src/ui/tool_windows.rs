//! The panels around the editor on screen: the bars with their icons, the room they take or
//! cover, and what is dragged and picked to arrange them.

use super::panel_icons::panel_icon;
use crate::bars::{self, BarButton, ButtonBar, Side, Used};
use crate::button::IconButton;
use crate::menu;
use crate::panel_header::PanelHeader;
use crate::tabs::{self, Tab, TabStrip};
use crate::theme::bar;
use crate::theme::text;
use crate::tool_windows::{DATA, Edge, Fit, Panel, RESULTS, Slot, ToolWindows, strip, tabs_of};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, Context, Dock, FontId, Frame, Sidebar, Stroke, Ui, i18n, pal};
use egui::{Id, LayerId, Order, Pos2, Rect, Response, Sense, vec2};
use std::borrow::Cow;

/// How far the grab of an edge reaches into its panel.
const GRAB: f32 = 5.0;

/// What was picked for a panel in its menu, or by its icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PanelAction {
    Toggle(Panel),
    Hide(Panel),
    Move(Panel, Slot),
    Fit(Panel, Fit),
    AutoHide(Panel, bool),
    Reset,
}

/// Where the parts of the window were last drawn, for clicks and drags.
#[derive(Default)]
pub(crate) struct Places {
    /// The room between the bars with the icons.
    content: Option<Rect>,
    /// What of it the panels at the sides can have: less when the bottom goes below them.
    sides: Option<Rect>,
    /// The open panels.
    panels: Vec<(Panel, Rect)>,
    /// The icons, of the last frame and of this one.
    icons: Vec<(Panel, Rect)>,
    drawing: Vec<(Panel, Rect)>,
    /// The panel whose icon the pointer holds.
    held: Option<Panel>,
    /// What was picked while the panels were drawn: done after it, so that no panel is drawn in
    /// two places in a frame.
    asked: Vec<PanelAction>,
}

/// The name of a panel. That of a group is not the name of its first tab.
pub(super) fn title(panel: Panel) -> Cow<'static, str> {
    match panel {
        Panel::Side(Sidebar::Project) => t!("rail.project"),
        Panel::Side(Sidebar::Git) => Cow::Borrowed("Git"),
        Panel::Side(Sidebar::Reviews) => Cow::Borrowed("PR"),
        Panel::Side(Sidebar::Specs) => t!("rail.tasks"),
        DATA => t!("rail.data"),
        RESULTS => t!("dock.tab.results"),
        Panel::Side(Sidebar::Scratches) => t!("rail.scratches"),
        Panel::Agent => Cow::Borrowed("Agent"),
        Panel::Http => Cow::Borrowed("HTTP"),
        Panel::Dock(dock) => super::dock::dock_title(dock),
    }
}

fn slot_name(slot: Slot) -> Cow<'static, str> {
    match slot {
        Slot::LeftTop => t!("panels.left_top"),
        Slot::LeftBottom => t!("panels.left_bottom"),
        Slot::BottomLeft => t!("panels.bottom_left"),
        Slot::BottomRight => t!("panels.bottom_right"),
        Slot::RightTop => t!("panels.right_top"),
        Slot::RightBottom => t!("panels.right_bottom"),
    }
}

/// The entries that arrange a panel, for its icon's context menu and its own menu.
fn arrange_menu(
    ui: &mut Ui,
    windows: &ToolWindows,
    panel: Panel,
    focus: bool,
) -> Option<PanelAction> {
    let setup = windows.setup(panel);
    let mut action = None;
    let first = menu::submenu(ui, t!("panels.move_to"), |ui| {
        for slot in Slot::ALL {
            if menu::choice(ui, setup.slot == slot, slot_name(slot)).clicked() {
                action = Some(PanelAction::Move(panel, slot));
            }
        }
    });
    if focus {
        first.response.request_focus();
    }
    menu::separator(ui);
    for (fit, label) in [
        (Fit::Push, t!("panels.push")),
        (Fit::Cover, t!("panels.cover")),
    ] {
        if menu::choice(ui, setup.fit == fit, label).clicked() {
            action = Some(PanelAction::Fit(panel, fit));
        }
    }
    let mut auto_hide = setup.auto_hide;
    if menu::option(ui, &mut auto_hide, t!("panels.auto_hide")) {
        action = Some(PanelAction::AutoHide(panel, auto_hide));
    }
    menu::separator(ui);
    if menu::item(ui, t!("panels.reset")).clicked() {
        action = Some(PanelAction::Reset);
    }
    if windows.is_there(panel) && menu::item(ui, t!("panels.hide")).clicked() {
        action = Some(PanelAction::Hide(panel));
    }
    if action.is_some() {
        ui.close();
    }
    action
}

/// The button with three dots that opens a panel's menu.
fn menu_button(
    ui: &mut Ui,
    windows: &ToolWindows,
    panel: Panel,
    own: impl FnOnce(&mut Ui),
) -> Option<PanelAction> {
    let label = t!("panels.options", name = title(panel));
    let response = ui.add(IconButton::new(MenuIcon::Dots, label));
    menu::below(&response)
        .show(|ui| {
            own(ui);
            arrange_menu(ui, windows, panel, false)
        })
        .and_then(|menu| menu.inner)
}

/// What a button of a bar opens.
#[derive(Clone, Copy, Debug, Hash, PartialEq)]
pub(super) enum BarItem {
    Panel(Panel),
    Search,
    Settings,
}

/// The part of the window that shows a panel, for the button that opens it.
fn panel_id(panel: Panel) -> Id {
    Id::unique(("panel", panel))
}

/// The context menu of the button of a panel. The keyboard opens it beside the button, and then
/// the focus goes to its first entry, and back once it is closed.
fn bar_menu(
    used: &Used<BarItem>,
    side: Side,
    windows: &ToolWindows,
    panel: Panel,
) -> Option<PanelAction> {
    let response = &used.response;
    let ctx = &response.ctx;
    let key = response.id.with("menu-by-keys");
    if used.menu {
        egui::Popup::open_id(ctx, egui::Popup::default_response_id(response));
        ctx.data_mut(|data| data.insert_temp(key, true));
    } else if response.secondary_clicked() {
        ctx.data_mut(|data| data.remove::<bool>(key));
    }
    let by_keys = ctx.data(|data| data.get_temp::<bool>(key)).is_some();
    let mut popup = menu::context(response);
    if by_keys {
        popup = popup.anchor(response.rect).align(match side {
            Side::Left => egui::RectAlign::RIGHT_START,
            Side::Right => egui::RectAlign::LEFT_START,
            Side::Bottom => egui::RectAlign::TOP_START,
        });
    }
    let mut picked = None;
    popup.show(|ui| picked = arrange_menu(ui, windows, panel, used.menu));
    let open = egui::Popup::is_id_open(ctx, egui::Popup::default_response_id(response));
    if by_keys && !open {
        ctx.data_mut(|data| data.remove::<bool>(key));
        if !ctx.input(|input| input.pointer.any_released()) {
            ctx.memory_mut(|memory| memory.request_focus(response.id));
        }
    }
    picked
}

/// A line by which an edge is resized; it lies inside `area`, the panel's own room.
fn grab(area: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Left => area.split_left_right_at_x(area.right() - GRAB).1,
        Edge::Right => area.split_left_right_at_x(area.left() + GRAB).0,
        Edge::Bottom => area.split_top_bottom_at_y(area.top() + GRAB).0,
    }
}

/// Hides the panels at the bottom.
const HIDE_BOTTOM: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::J);

impl App {
    /// The buttons of the panels at one place, for the bar of its edge.
    pub(super) fn slot_buttons(&self, slot: Slot) -> Vec<BarButton<BarItem>> {
        let panels = self.panels.icons(slot).into_iter();
        let panels = panels.filter(|panel| self.has_icon(*panel));
        panels.map(|panel| self.panel_button(panel)).collect()
    }

    fn panel_button(&self, panel: Panel) -> BarButton<BarItem> {
        let name = title(panel);
        let open = self.panels.is_there(panel);
        let button = BarButton::new(BarItem::Panel(panel), panel_icon(panel), &*name);
        let button = button.panel(open, panel_id(panel));
        match panel {
            Panel::Side(Sidebar::Git) if self.git.count() > 0 => {
                button.news(t!("bars.git.changes", name = name))
            }
            Panel::Dock(Dock::Problems) => {
                let (errors, warnings) = self.problem_counts();
                if errors + warnings == 0 {
                    return button;
                }
                let mut spoken = vec![name.into_owned()];
                if errors > 0 {
                    spoken.push(i18n::plural("bars.errors", errors));
                }
                if warnings > 0 {
                    spoken.push(i18n::plural("bars.warnings", warnings));
                }
                button.count(errors + warnings, errors > 0, spoken.join(", "))
            }
            Panel::Dock(Dock::Run) => match self.runs_news() {
                Some(crate::execution::State::Running) => {
                    button.runs(false, t!("run_panel.news.running", name = name))
                }
                Some(_) => button.runs(true, t!("run_panel.news.failed", name = name)),
                None => button,
            },
            _ => button,
        }
    }

    /// A click on a button opens or closes its panel, a drag moves it, and its menu lists what
    /// else can be done with it.
    pub(super) fn bar_used(&mut self, used: Vec<Used<BarItem>>, side: Side, ctx: &Context) {
        for used in used {
            let BarItem::Panel(panel) = used.value else {
                if used.response.clicked() {
                    self.open_from_bar(used.value, ctx);
                }
                continue;
            };
            self.places.drawing.push((panel, used.response.rect));
            let picked = bar_menu(&used, side, &self.panels, panel);
            let clicked = used.response.clicked();
            let clicked = clicked.then_some(PanelAction::Toggle(panel));
            self.places.asked.extend(picked.or(clicked));
            if used.response.drag_started() {
                self.places.held = Some(panel);
            }
        }
    }

    /// The results that there are, as the tabs of their panel.
    pub(super) fn result_docks(&self) -> Vec<Dock> {
        let there = |dock: Dock| match dock {
            Dock::Tests => self.tests.runner.is_some(),
            Dock::Http => self.http.has_result(),
            Dock::Elasticsearch => !self.elastic.result.is_empty(),
            Dock::Sql => self.db.has_result(),
            _ => false,
        };
        let docks = tabs_of(RESULTS).iter().filter_map(|panel| match panel {
            Panel::Dock(dock) => Some(*dock),
            _ => None,
        });
        docks.filter(|dock| there(*dock)).collect()
    }

    /// Opens a panel from its button, or closes it. The results open at one that there is.
    fn toggle_panel(&mut self, panel: Panel) {
        if self.panels.is_there(panel) {
            self.panels.close(panel);
            return;
        }
        if panel == RESULTS {
            let there = self.result_docks();
            let front = self.panels.front(panel);
            if let Some(first) = there.first()
                && !there.iter().any(|dock| Panel::Dock(*dock) == front)
            {
                self.panels.bring((*first).into());
            }
        }
        self.show_panel(self.panels.front(panel));
    }

    /// Shows a panel that the person asked for, with what it needs to have read.
    pub(crate) fn show_panel(&mut self, panel: Panel) {
        self.panels.show(panel);
        match panel {
            Panel::Dock(Dock::Terminal) => self.shell.focus = true,
            Panel::Dock(Dock::Tests) => self.tests.enter(),
            Panel::Dock(Dock::Search) => self.search.focus = true,
            Panel::Side(Sidebar::Git) | Panel::Dock(Dock::History | Dock::Branches) => {
                self.git.wanted = true;
            }
            _ => {}
        }
    }

    /// Whether a panel has anything to show in this project. An open one always has its icon,
    /// except the agent: its button is in the title bar.
    fn has_icon(&self, panel: Panel) -> bool {
        if panel == Panel::Agent {
            return false;
        }
        self.panels.is_there(panel)
            || match panel {
                RESULTS => !self.result_docks().is_empty(),
                Panel::Dock(Dock::Search) => self.preferences.search_pinned,
                Panel::Dock(Dock::Usages) => !self.usages.is_empty(),
                Panel::Dock(Dock::Debug) => {
                    let debugger = &self.debugger;
                    debugger.session.is_some() || debugger.building || debugger.error.is_some()
                }
                Panel::Dock(Dock::Run) => self.workspace.is_some(),
                _ => true,
            }
    }

    fn arrange_panel(&mut self, action: PanelAction) {
        match action {
            PanelAction::Toggle(panel) => {
                self.toggle_panel(panel);
                return;
            }
            PanelAction::Hide(panel) => {
                self.panels.close(panel);
                return;
            }
            PanelAction::Move(panel, slot) => self.panels.move_to(panel, slot, None),
            PanelAction::Fit(panel, fit) => self.panels.set_fit(panel, fit),
            PanelAction::AutoHide(panel, on) => self.panels.set_auto_hide(panel, on),
            PanelAction::Reset => self.panels.reset(),
        }
        self.keep_panels();
    }

    /// Writes the places and sizes of the panels to the preferences.
    fn keep_panels(&mut self) {
        self.preferences.tool_windows = self.panels.saved();
        self.save_preferences();
    }

    /// The menu of a panel and the button that hides it, from right to left.
    pub(crate) fn panel_buttons(&mut self, ui: &mut Ui, panel: Panel, hide: &str) {
        self.panel_buttons_with(ui, panel, hide, |_| {});
    }

    /// The same, with entries of the panel's own at the top of its menu.
    pub(crate) fn panel_buttons_with(
        &mut self,
        ui: &mut Ui,
        panel: Panel,
        hide: &str,
        own: impl FnOnce(&mut Ui),
    ) {
        let mut close = IconButton::close(hide);
        if self.panels.setup(panel).slot.edge() == Edge::Bottom {
            close = close.shortcut(HIDE_BOTTOM);
        }
        let mut action = ui.add(close).clicked().then_some(PanelAction::Hide(panel));
        action = menu_button(ui, &self.panels, panel, own).or(action);
        self.places.asked.extend(action);
    }

    /// The bar above the status bar with the buttons of the bottom panels.
    pub(crate) fn bottom_bar(&mut self, root: &mut Ui) {
        self.places.icons = std::mem::take(&mut self.places.drawing);
        let ctx = &root.ctx().clone();
        let labels = !self.preferences.navigation_icons_only || self.icon_atlas.is_none();
        let buttons = ButtonBar::new(t!("bars.bottom"), Side::Bottom)
            .labels(labels)
            .group(self.slot_buttons(Slot::BottomLeft))
            .end(self.slot_buttons(Slot::BottomRight));
        let [side, _, above] = bar::MARGIN;
        let frame = Frame::new().fill(pal().rail);
        let used = egui::Panel::bottom("panel-icons")
            .exact_size(bar::HEIGHT)
            .resizable(false)
            .frame(frame.inner_margin(egui::Margin::symmetric(side, above)))
            .show(root, |ui| buttons.show(ui, self.icon_atlas.as_ref()))
            .inner;
        self.bar_used(used, Side::Bottom, ctx);
    }

    /// Closes the panels that hide on their own when something else was clicked.
    pub(crate) fn hide_left_panels(&mut self, ctx: &Context) {
        let pressed = ctx.input(|input| {
            let pressed = input.pointer.any_pressed();
            input.pointer.interact_pos().filter(|_| pressed)
        });
        let Some(at) = pressed else {
            return;
        };
        if self.places.content.is_none_or(|area| !area.contains(at)) {
            return;
        }
        // A menu or a dialog may belong to the panel.
        let ours = ctx.layer_id_at(at).is_none_or(|layer| {
            let panel = |(panel, _): &(Panel, Rect)| cover_id(*panel) == layer.id;
            layer.order == Order::Background || self.places.panels.iter().any(panel)
        });
        if !ours {
            return;
        }
        let left: Vec<Panel> = self
            .places
            .panels
            .iter()
            .filter(|(panel, rect)| self.panels.hides(*panel) && !rect.expand(GRAB).contains(at))
            .map(|(panel, _)| *panel)
            .collect();
        for panel in left {
            self.panels.close(panel);
        }
    }

    /// The panels that take room from the editor, but not those at the bottom that lie between
    /// the sides: they belong to the workbench. Whether there is nothing left for the editor.
    pub(crate) fn edge_panels(&mut self, root: &mut Ui) -> bool {
        // All agent entry points request the same panel, including project startup.
        if self.preferences.agent_in_tab && self.panels.shows(Panel::Agent) {
            self.panels.hide(Panel::Agent);
            self.show_tool(crate::tools::Tool::Agent);
        } else if !self.preferences.agent_in_tab && self.tools.contains(&crate::tools::Tool::Agent)
        {
            self.panels.show(Panel::Agent);
            self.close_tool(crate::tools::Tool::Agent);
        }
        self.panels.set_window(root.ctx().content_rect().width());
        self.places.content = Some(root.available_rect_before_wrap());
        self.places.panels.clear();
        let ctx = root.ctx().clone();
        if let Some((path, directory)) = self.tree_state.confirm_delete.clone()
            && let Some(action) = super::tree_menu::delete_dialog(&ctx, &path, directory)
        {
            self.tree_action(action, &ctx);
        }
        if self.preferences.wide_bottom_panel && self.bottom_panels(root) {
            return true;
        }
        self.side_panels(root);
        false
    }

    /// The panels at the sides that make the editor narrower.
    fn side_panels(&mut self, root: &mut Ui) {
        let content = root.available_rect_before_wrap();
        self.places.sides = Some(content);
        for edge in [Edge::Left, Edge::Right] {
            let panels = self.panels.at(edge, Fit::Push);
            if panels.is_empty() {
                continue;
            }
            let size = self.panels.pushed_width(edge, content.width());
            let side = match edge {
                Edge::Left => egui::Panel::left("panels-left"),
                _ => egui::Panel::right("panels-right"),
            };
            side.exact_size(size)
                .resizable(false)
                .frame(Frame::new().fill(pal().side))
                .show(root, |ui| self.pushed(ui, edge, &panels));
        }
    }

    /// The panels at the bottom that make the editor lower; whether they take all of its room.
    pub(super) fn bottom_panels(&mut self, ui: &mut Ui) -> bool {
        let panels = self.panels.at(Edge::Bottom, Fit::Push);
        if panels.is_empty() {
            return false;
        }
        let maximized = self.panels.maximized;
        let room = ui.available_height();
        let size = if maximized {
            room
        } else {
            self.panels.size(Edge::Bottom, room)
        };
        egui::Panel::bottom("panels-bottom")
            .exact_size(size)
            .resizable(false)
            .frame(Frame::new().fill(pal().terminal))
            .show(ui, |ui| self.pushed(ui, Edge::Bottom, &panels));
        maximized
    }

    /// The one or two panels that share the room of an edge.
    fn pushed(&mut self, ui: &mut Ui, edge: Edge, panels: &[Panel]) {
        let area = ui.max_rect();
        for &panel in panels {
            let part = if panels.len() > 1 {
                self.panels.half(self.panels.setup(panel).slot, area)
            } else {
                area
            };
            self.panel_in(ui, part, panel);
        }
        if panels.len() > 1 {
            self.split_line(ui, edge, area);
        }
        self.resize_line(ui, edge, area);
        ui.advance_cursor_after_rect(area);
    }

    /// The panels that lie over the editor, which has the room `center`.
    pub(crate) fn covering_panels(&mut self, ctx: &Context, center: Rect) {
        let content = self.places.content.unwrap_or(center);
        let sides = self.places.sides.unwrap_or(content);
        let below = if self.preferences.wide_bottom_panel {
            content
        } else {
            center
        };
        for edge in [Edge::Left, Edge::Right, Edge::Bottom] {
            let bottom = edge == Edge::Bottom;
            for panel in self.panels.at(edge, Fit::Cover) {
                let whole = if bottom { below } else { sides };
                let size = if bottom && self.panels.maximized {
                    whole.height()
                } else if bottom {
                    self.panels.size(edge, whole.height())
                } else {
                    self.panels.size(edge, whole.width())
                };
                let area = strip(whole, edge, size);
                let slot = self.panels.setup(panel).slot;
                let rect = self.panels.cover(slot, area);
                egui::Area::new(cover_id(panel))
                    .order(Order::Middle)
                    .fixed_pos(rect.min)
                    .constrain(false)
                    .show(ctx, |ui| {
                        // Nothing under the panel is to be clicked through it.
                        ui.allocate_rect(rect, Sense::click_and_drag());
                        // The panel beside it at this edge has no shadow on it.
                        let shaded = if self.panels.at(edge, Fit::Cover).len() > 1 {
                            beyond(whole, edge, area)
                        } else {
                            whole
                        };
                        ui.painter()
                            .with_clip_rect(shaded)
                            .add(cover_shadow().as_shape(rect, 0.0));
                        self.panel_in(ui, rect, panel);
                        // On top of what the panel paints up to its edges.
                        edge_line(ui, edge, rect);
                        if rect != area {
                            self.split_line(ui, edge, area);
                        }
                        self.resize_line(ui, edge, rect);
                    });
            }
        }
        self.drag_icon(ctx, content, (sides, below));
        for action in std::mem::take(&mut self.places.asked) {
            if let PanelAction::Hide(panel) = action
                && !ctx.input(|input| input.pointer.any_released())
            {
                // The button that hid it is gone, and the keyboard goes on where it opens.
                let button = bars::button_id(BarItem::Panel(panel));
                ctx.memory_mut(|memory| memory.request_focus(button));
            }
            self.arrange_panel(action);
            ctx.request_repaint();
        }
    }

    /// One panel in its room.
    fn panel_in(&mut self, ui: &mut Ui, rect: Rect, panel: Panel) {
        self.places.panels.push((panel, rect));
        let builder = egui::UiBuilder::new()
            .scope_id(panel_id(panel))
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .accessibility_role(egui::accesskit::Role::Pane);
        let mut part = ui.new_child(builder);
        ui.ctx()
            .accesskit_node_builder(part.unique_id(), |node| node.set_label(title(panel)));
        part.set_clip_rect(rect.intersect(ui.clip_rect()));
        let ctx = &ui.ctx().clone();
        match panel {
            DATA => {
                part.painter().rect_filled(rect, 0.0, pal().side);
                self.data_panel(&mut part, ctx);
            }
            Panel::Side(page) => {
                Frame::new()
                    .fill(pal().side)
                    .inner_margin(egui::Margin {
                        top: 0,
                        ..egui::Margin::same(crate::theme::panel::SIDE)
                    })
                    .show(&mut part, |ui| self.sidebar_page(ui, ctx, page));
            }
            Panel::Agent => {
                part.painter().rect_filled(rect, 0.0, pal().agent);
                self.agent_panel(&mut part, ctx);
            }
            Panel::Dock(_) => {
                part.painter().rect_filled(rect, 0.0, pal().terminal);
                if let Panel::Dock(dock) = self.panels.front(panel) {
                    self.dock_panel(&mut part, ctx, dock);
                }
            }
            // A tab of the data.
            Panel::Http => {}
        }
    }

    /// The data sources, and what the project has for HTTP requests.
    fn data_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.spacing_mut().item_spacing.y = 0.0;
        PanelHeader::new(&title(DATA)).show(ui, |ui| {
            self.panel_buttons(ui, DATA, &t!("sidebar.hide"));
        });
        let mut front = self.panels.front(DATA);
        let tabs = [
            Tab::new(DATA, t!("rail.databases")),
            Tab::new(Panel::Http, "HTTP"),
        ];
        let strip = TabStrip::new(title(DATA), tabs).show(ui, &mut front);
        if strip.pressed {
            self.panels.bring(front);
        }
        tabs::panel(ui, strip.selected, |ui| {
            if front == Panel::Http {
                self.http_side_panel(ui);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("data-sources")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.database_panel(ui, ctx));
            }
        });
    }

    /// The inner side of an edge, by which its size is changed.
    fn resize_line(&mut self, ui: &Ui, edge: Edge, area: Rect) {
        if edge == Edge::Bottom && self.panels.maximized {
            return;
        }
        let bottom = edge == Edge::Bottom;
        // Two covering panels of an edge each have a line of their own.
        let id = Id::unique(("panel-resize", edge as u8, ui.layer_id().id));
        let cursor = if bottom {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        };
        let response = line(ui, id, grab(area, edge), !bottom, cursor);
        if let Some(pointer) = response
            .interact_pointer_pos()
            .filter(|_| response.dragged())
        {
            let size = match edge {
                Edge::Left => pointer.x - area.left(),
                Edge::Right => area.right() - pointer.x,
                Edge::Bottom => area.bottom() - pointer.y,
            };
            self.panels.set_size(edge, size);
            ui.ctx().request_repaint();
        }
        if response.double_clicked() {
            self.panels.reset_size(edge);
            self.keep_panels();
        }
        if response.drag_stopped() {
            // What it was let go at may be more than there is room for.
            let content = self.places.content.unwrap_or(area);
            let room = if bottom {
                content.height()
            } else {
                content.width()
            };
            self.panels.set_size(edge, self.panels.size(edge, room));
            self.keep_panels();
        }
    }

    /// The line between the two panels of an edge.
    fn split_line(&mut self, ui: &Ui, edge: Edge, area: Rect) {
        let bottom = edge == Edge::Bottom;
        let first = match edge {
            Edge::Left => Slot::LeftTop,
            Edge::Right => Slot::RightTop,
            Edge::Bottom => Slot::BottomLeft,
        };
        let part = self.panels.half(first, area);
        let place = if bottom {
            Rect::from_x_y_ranges(part.right() - 2.5..=part.right() + 2.5, area.y_range())
        } else {
            Rect::from_x_y_ranges(area.x_range(), part.bottom() - 2.5..=part.bottom() + 2.5)
        };
        let stroke = Stroke::new(1.0_f32, pal().line);
        if bottom {
            ui.painter()
                .vline(place.center().x, place.y_range(), stroke);
        } else {
            ui.painter()
                .hline(place.x_range(), place.center().y, stroke);
        }
        let cursor = if bottom {
            egui::CursorIcon::ResizeHorizontal
        } else {
            egui::CursorIcon::ResizeVertical
        };
        let id = Id::unique(("panel-split", edge as u8, ui.layer_id().id));
        let response = line(ui, id, place, bottom, cursor);
        if let Some(pointer) = response
            .interact_pointer_pos()
            .filter(|_| response.dragged())
        {
            self.panels.drag_split(edge, area, pointer);
            ui.ctx().request_repaint();
        }
        if response.drag_stopped() {
            self.keep_panels();
        }
    }

    /// Shows where the icon held by the pointer would put its panel, and moves it there once it
    /// is let go. Escape lets it stay where it was.
    fn drag_icon(&mut self, ctx: &Context, content: Rect, rooms: (Rect, Rect)) {
        let Some(panel) = self.places.held else {
            return;
        };
        let (pointer, down, escape) = ctx.input(|input| {
            (
                input.pointer.interact_pos(),
                input.pointer.any_down(),
                input.key_pressed(egui::Key::Escape),
            )
        });
        let target = pointer.and_then(|pointer| self.icon_target(panel, content, pointer));
        if escape || !down {
            self.places.held = None;
            ctx.request_repaint();
            if let Some((slot, before)) = target.filter(|_| !escape) {
                self.panels.move_to(panel, slot, before);
                self.keep_panels();
            }
            return;
        }
        let layer = LayerId::new(Order::Tooltip, Id::unique("panel-drop"));
        let painter = ctx.layer_painter(layer);
        if let Some((slot, _)) = target {
            let area = self.drop_area(panel, slot, rooms);
            painter.rect(
                area.shrink(2.0),
                4.0,
                pal().accent.gamma_multiply(0.16),
                Stroke::new(1.5_f32, pal().accent),
                egui::StrokeKind::Inside,
            );
            let at = area.center();
            let name = format!("{} \u{b7} {}", title(panel), slot_name(slot));
            let label = painter.layout_no_wrap(name, FontId::proportional(text::BODY), pal().ink);
            let back = Rect::from_center_size(at, label.size() + vec2(20.0, 12.0));
            painter.rect_filled(back, 6.0, pal().card);
            painter.galley(at - label.size() / 2.0, label, pal().ink);
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        ctx.request_repaint();
    }

    /// The place an icon goes to when it is let go here, and the icon it comes before.
    fn icon_target(
        &self,
        panel: Panel,
        content: Rect,
        pointer: Pos2,
    ) -> Option<(Slot, Option<Panel>)> {
        let icon = self.places.icons.iter().chain(&self.places.drawing);
        let over = icon
            .filter(|(_, rect)| rect.expand(2.0).contains(pointer))
            .map(|(other, _)| *other)
            .next_back();
        match over {
            Some(other) if other == panel => None,
            Some(other) => Some((self.panels.setup(other).slot, Some(other))),
            None => Slot::under(content, pointer).map(|slot| (slot, None)),
        }
    }

    /// The room a panel would have at a place, next to what is open there now. It is a part of
    /// what the `sides` or the bottom can have.
    fn drop_area(&self, panel: Panel, slot: Slot, (sides, below): (Rect, Rect)) -> Rect {
        let mut windows = self.panels.clone();
        windows.move_to(panel, slot, None);
        windows.show(panel);
        let edge = slot.edge();
        let (whole, room) = if edge == Edge::Bottom {
            (below, below.height())
        } else {
            (sides, sides.width())
        };
        windows.cover(slot, strip(whole, edge, windows.size(edge, room)))
    }

    /// Where the icon of a panel was last drawn.
    #[cfg(test)]
    pub(crate) fn icon_rect(&self, panel: impl Into<Panel>) -> Option<Rect> {
        let panel = panel.into();
        let mut icons = self.places.icons.iter().chain(&self.places.drawing);
        icons
            .find(|(other, _)| *other == panel)
            .map(|(_, rect)| *rect)
    }
}

/// A line that is dragged, lit up while it is held. It is upright or level.
pub(crate) fn line(
    ui: &Ui,
    id: Id,
    place: Rect,
    upright: bool,
    cursor: egui::CursorIcon,
) -> Response {
    let response = ui.interact(place, id, Sense::DRAG | Sense::CLICK);
    if response.hovered() || response.dragged() {
        let stroke = Stroke::new(2.0_f32, pal().accent);
        if upright {
            ui.painter()
                .vline(place.center().x, place.y_range(), stroke);
        } else {
            ui.painter()
                .hline(place.x_range(), place.center().y, stroke);
        }
        ui.ctx().set_cursor_icon(cursor);
    }
    response
}

/// The room of the editor beyond a panel that covers it.
fn beyond(whole: Rect, edge: Edge, area: Rect) -> Rect {
    let mut rest = whole;
    match edge {
        Edge::Left => rest.min.x = area.right(),
        Edge::Right => rest.max.x = area.left(),
        Edge::Bottom => rest.max.y = area.top(),
    }
    rest
}

/// The shadow of a panel on the editor it covers.
fn cover_shadow() -> egui::Shadow {
    egui::Shadow {
        offset: [0, 0],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(if pal().is_light() { 28 } else { 90 }),
    }
}

/// The line between a covering panel and the editor: the one that a panel beside it has.
fn edge_line(ui: &Ui, edge: Edge, rect: Rect) {
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    let half = stroke.width / 2.0;
    match edge {
        Edge::Left => ui
            .painter()
            .vline(rect.right() - half, rect.y_range(), stroke),
        Edge::Right => ui
            .painter()
            .vline(rect.left() + half, rect.y_range(), stroke),
        Edge::Bottom => ui
            .painter()
            .hline(rect.x_range(), rect.top() + half, stroke),
    };
}

fn cover_id(panel: Panel) -> Id {
    Id::unique(("panel-cover", panel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use crate::tool_windows::HISTORY;
    use egui::{Event, Modifiers, PointerButton, pos2};
    use std::{fs, io};

    const TERMINAL: Panel = Panel::Dock(Dock::Terminal);
    const PROBLEMS: Panel = Panel::Dock(Dock::Problems);
    const PROJECT: Panel = Panel::Side(Sidebar::Project);

    struct Harness {
        ctx: Context,
        app: App,
        time: f64,
        _project: tempfile::TempDir,
    }

    impl Harness {
        fn new() -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            fs::write(project.path().join("a.rs"), "fn a() {}\n")?;
            let ctx = Context::default();
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.preferences_path = None;
            app.language_servers = false;
            app.open_project(project.path(), &ctx);
            app.open_tab(std::path::Path::new("a.rs"));
            app.panels.hide(TERMINAL);
            let mut harness = Self {
                ctx,
                app,
                time: 0.0,
                _project: project,
            };
            harness.rest();
            Ok(harness)
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let _ = self.ctx.run_ui_quiet(input, |ui| app.draw(ui));
        }

        fn rest(&mut self) {
            for _ in 0..3 {
                self.frame(vec![]);
            }
        }

        fn button(&mut self, pos: Pos2, pressed: bool) {
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }

        fn click(&mut self, pos: Pos2) {
            self.time += 1.0;
            self.frame(vec![Event::PointerMoved(pos)]);
            self.button(pos, true);
            self.button(pos, false);
            self.rest();
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.time += 1.0;
            self.frame(vec![Event::PointerMoved(from)]);
            self.button(from, true);
            self.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![Event::PointerMoved(to)]);
            self.button(to, false);
            self.rest();
        }

        fn key(&mut self, modifiers: Modifiers, key: egui::Key) {
            for pressed in [true, false] {
                self.frame(vec![
                    Event::ModifiersChanged(modifiers),
                    Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    },
                ]);
            }
            self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
            self.rest();
        }

        /// Puts the keyboard focus on the button of a panel.
        fn focus(&mut self, panel: Panel) {
            let id = bars::button_id(BarItem::Panel(panel));
            self.ctx.memory_mut(|memory| memory.request_focus(id));
            self.rest();
        }

        fn focused(&self, panel: Panel) -> bool {
            let id = bars::button_id(BarItem::Panel(panel));
            self.ctx.memory(egui::Memory::focused) == Some(id)
        }

        fn icon(&self, panel: Panel) -> Pos2 {
            self.app.icon_rect(panel).expect("an icon").center()
        }

        fn rect(&self, panel: Panel) -> Rect {
            let mut panels = self.app.places.panels.iter();
            let found = panels.find(|(other, _)| *other == panel);
            found.expect("an open panel").1
        }

        fn editor(&self) -> Rect {
            self.app.pane_rects[0].1
        }
    }

    #[test]
    fn an_icon_opens_and_closes_its_panel() -> io::Result<()> {
        let mut harness = Harness::new()?;
        for panel in [HISTORY, PROBLEMS, DATA, Panel::Side(Sidebar::Git)] {
            harness.click(harness.icon(panel));
            assert!(harness.app.panels.shows(panel), "{panel:?}");
        }
        harness.click(harness.icon(PROBLEMS));
        assert!(!harness.app.panels.shows(PROBLEMS));
        // What a panel shows stays inside it, below its title.
        harness.app.panels.show(TERMINAL);
        harness.rest();
        let shell = Id::unique("neruvik-shell");
        let screen = harness.ctx.read_response(shell).expect("a shell").rect;
        let panel = harness.rect(TERMINAL);
        assert!(panel.contains_rect(screen), "{panel} {screen}");
        assert!(screen.height() > panel.height() * 0.5);
        Ok(())
    }

    #[test]
    fn the_keyboard_opens_a_panel_and_its_menu() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.focus(PROBLEMS);
        harness.key(Modifiers::NONE, egui::Key::Enter);
        assert!(harness.app.panels.shows(PROBLEMS) && harness.focused(PROBLEMS));
        // Elsewhere this key runs the chosen configuration.
        harness.key(Modifiers::SHIFT, egui::Key::F10);
        assert!(egui::Popup::is_any_open(&harness.ctx));
        assert!(harness.app.execution.runs.tabs().is_empty());
        assert!(!harness.focused(PROBLEMS), "the menu has the focus");
        harness.key(Modifiers::NONE, egui::Key::Escape);
        assert!(!egui::Popup::is_any_open(&harness.ctx));
        assert!(harness.focused(PROBLEMS));
        harness.key(Modifiers::NONE, egui::Key::Space);
        assert!(!harness.app.panels.shows(PROBLEMS));
        Ok(())
    }

    #[test]
    fn a_panel_hidden_with_the_keyboard_gives_the_focus_to_its_button() -> io::Result<()> {
        let mut harness = Harness::new()?;
        for by_mouse in [false, true] {
            harness.app.panels.show(PROBLEMS);
            harness.rest();
            harness.app.places.asked.push(PanelAction::Hide(PROBLEMS));
            if by_mouse {
                harness.ctx.memory_mut(egui::Memory::stop_text_input);
                harness.button(pos2(700.0, 300.0), true);
                harness.app.panels.show(PROBLEMS);
                harness.app.places.asked.push(PanelAction::Hide(PROBLEMS));
                harness.button(pos2(700.0, 300.0), false);
            } else {
                harness.frame(vec![]);
            }
            harness.rest();
            assert!(!harness.app.panels.shows(PROBLEMS));
            assert_eq!(harness.focused(PROBLEMS), !by_mouse);
        }
        Ok(())
    }

    #[test]
    fn the_icons_at_the_bottom_are_in_one_line_below_the_panels() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness
            .app
            .arrange_panel(PanelAction::Move(HISTORY, Slot::BottomRight));
        harness.app.panels.show(PROBLEMS);
        harness.rest();
        let icon = |panel| harness.app.icon_rect(panel).expect("an icon");
        let (left, right) = (icon(PROBLEMS), icon(HISTORY));
        assert_eq!(left.y_range(), right.y_range());
        harness.app.panels.show(Panel::Agent);
        harness.rest();
        for panel in [PROJECT, PROBLEMS, Panel::Agent] {
            assert!(harness.rect(panel).bottom() <= left.top(), "{panel:?}");
        }
        assert!(left.bottom() <= 900.0 - 31.0, "{left}");
        Ok(())
    }

    #[test]
    fn a_dragged_icon_moves_its_panel() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.click(harness.icon(PROBLEMS));
        // To the lower half of the left side, which the project's files have alone.
        let whole = harness.rect(PROJECT);
        harness.drag(harness.icon(PROBLEMS), pos2(120.0, 700.0));
        assert_eq!(harness.app.panels.setup(PROBLEMS).slot, Slot::LeftBottom);
        let (above, below) = (harness.rect(PROJECT), harness.rect(PROBLEMS));
        assert!(above.height() < whole.height() * 0.6);
        assert!((above.bottom() - below.top()).abs() < 1.0);
        assert!(harness.icon(PROBLEMS).x < 80.0, "the icon is at the left");
        // Dropped on another icon it goes before it.
        harness.drag(harness.icon(PROBLEMS), harness.icon(HISTORY));
        let icons = harness.app.panels.icons(Slot::BottomLeft);
        let at = |panel| icons.iter().position(|other| *other == panel);
        assert_eq!(at(PROBLEMS).map(|at| at + 1), at(HISTORY));
        assert_eq!(harness.rect(PROJECT), whole);
        // In the middle of the window nothing changes.
        harness.drag(harness.icon(PROBLEMS), pos2(700.0, 300.0));
        assert_eq!(harness.app.panels.icons(Slot::BottomLeft), icons);
        Ok(())
    }

    #[test]
    fn a_covering_panel_leaves_the_editor_its_room() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let pushed = harness.editor();
        harness
            .app
            .arrange_panel(PanelAction::Fit(PROJECT, Fit::Cover));
        harness.rest();
        assert!(harness.editor().left() < pushed.left() - 200.0);
        let panel = harness.rect(PROJECT);
        assert!(panel.right() > harness.editor().left() + 200.0);
        // It is on top: a click in it stays in it.
        harness.click(panel.center());
        assert!(harness.app.panels.shows(PROJECT));
        harness
            .app
            .arrange_panel(PanelAction::AutoHide(PROJECT, true));
        harness.click(panel.center());
        assert!(harness.app.panels.shows(PROJECT));
        harness.click(pos2(harness.editor().right() - 200.0, 400.0));
        assert!(!harness.app.panels.shows(PROJECT));
        harness.click(harness.icon(PROJECT));
        assert!(harness.app.panels.shows(PROJECT));
        harness.click(harness.icon(PROJECT));
        assert!(!harness.app.panels.shows(PROJECT));
        Ok(())
    }

    #[test]
    fn two_covering_panels_share_an_edge() -> io::Result<()> {
        let mut harness = Harness::new()?;
        for (panel, slot) in [
            (Panel::Agent, Slot::RightTop),
            (PROBLEMS, Slot::RightBottom),
        ] {
            harness.app.arrange_panel(PanelAction::Move(panel, slot));
            harness
                .app
                .arrange_panel(PanelAction::Fit(panel, Fit::Cover));
            harness.app.panels.show(panel);
        }
        harness.rest();
        let (above, below) = (harness.rect(Panel::Agent), harness.rect(PROBLEMS));
        assert_eq!(above.bottom(), below.top());
        assert_eq!(above.x_range(), below.x_range());
        let line = above.center_bottom();
        harness.drag(line, line - vec2(0.0, 100.0));
        assert!((above.bottom() - harness.rect(PROBLEMS).top() - 100.0).abs() < 4.0);
        Ok(())
    }

    #[test]
    fn edges_are_resized_and_split_by_their_lines() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let before = harness.rect(PROJECT);
        let line = pos2(before.right() - 2.0, 400.0);
        harness.drag(line, line + vec2(90.0, 0.0));
        let after = harness.rect(PROJECT).width();
        assert!((after - before.width() - 90.0).abs() < 4.0, "{after}");
        harness
            .app
            .arrange_panel(PanelAction::Move(HISTORY, Slot::BottomRight));
        harness.app.panels.show(HISTORY);
        harness.app.panels.show(PROBLEMS);
        harness.rest();
        let line = harness.rect(PROBLEMS).right_center();
        harness.drag(line, line - vec2(150.0, 0.0));
        let left = harness.rect(PROBLEMS);
        assert!((line.x - left.right() - 150.0).abs() < 4.0, "{left}");
        assert_eq!(left.right(), harness.rect(HISTORY).left());
        Ok(())
    }

    #[test]
    fn the_panels_of_a_group_are_tabs_of_one() -> io::Result<()> {
        let mut harness = Harness::new()?;
        // No result yet, and nothing to stop at.
        let hidden = [RESULTS, Panel::Dock(Dock::Usages), Panel::Dock(Dock::Debug)];
        for panel in hidden.into_iter().chain([Panel::Agent]) {
            assert!(harness.app.icon_rect(panel).is_none(), "{panel:?}");
        }
        harness.app.http.result = "HTTP/1.1 200 OK\n\n{}".into();
        harness.rest();
        harness.click(harness.icon(RESULTS));
        assert!(
            harness.app.panels.shows(Dock::Http),
            "the one that there is"
        );
        assert_eq!(harness.app.result_docks(), [Dock::Http]);
        harness.app.panels.show(Dock::Sql);
        harness.rest();
        assert!(harness.app.panels.is_there(RESULTS) && !harness.app.panels.shows(Dock::Http));
        harness.app.panels.hide(Dock::Http);
        assert!(
            harness.app.panels.shows(Dock::Sql),
            "another one is in front"
        );
        harness.click(harness.icon(RESULTS));
        assert!(!harness.app.panels.is_there(RESULTS));

        // The button opens the tab that was in front.
        harness.app.panels.show(Panel::Http);
        harness.rest();
        assert!(
            harness.rect(DATA).left() < 100.0,
            "with the panels at the left"
        );
        harness.click(harness.icon(DATA));
        harness.click(harness.icon(DATA));
        assert!(harness.app.panels.shows(Panel::Http));
        Ok(())
    }

    #[test]
    fn a_panel_with_tests_that_was_open_before_the_project_runs_nothing() -> io::Result<()> {
        const TESTS: Panel = Panel::Dock(Dock::Tests);
        let mut harness = Harness::new()?;
        // Each of these has a list that would run a program of the project.
        let next = tempfile::tempdir()?;
        for file in [
            "Cargo.toml",
            "go.mod",
            "pytest.ini",
            "phpunit.xml",
            "codeception.yml",
        ] {
            fs::write(next.path().join(file), "")?;
        }
        // No program here is a real one.
        crate::workspace::set_tools_dir(Some(next.path().into()));
        let settle = |harness: &mut Harness| {
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(8);
            harness.rest();
            while harness.app.tests.busy() {
                assert!(std::time::Instant::now() < limit);
                harness.app.poll_tests(&harness.ctx);
            }
            harness.rest();
        };
        let listed = |harness: &Harness| {
            let lists = harness.app.tests.lists.values();
            lists.filter(|list| list.loaded).count()
        };
        // The bottom is closed with its project, and a side stays open.
        harness.app.panels.move_to(TESTS, Slot::RightTop, None);
        harness.app.show_panel(TESTS);
        harness.rest();
        settle(&mut harness);
        harness.app.open_project(next.path(), &harness.ctx);
        settle(&mut harness);
        assert!(harness.app.panels.shows(TESTS));
        assert_eq!(harness.app.tests.runners.len(), 5);
        assert_eq!(listed(&harness), 0);

        harness.click(harness.icon(TESTS));
        assert_eq!(listed(&harness), 0, "closed");
        harness.click(harness.icon(TESTS));
        settle(&mut harness);
        assert_eq!(listed(&harness), 1, "the person opened it");
        Ok(())
    }

    #[test]
    fn a_wide_bottom_goes_below_the_sides() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.app.panels.show(PROBLEMS);
        harness.rest();
        let (side, bottom) = (harness.rect(PROJECT), harness.rect(PROBLEMS));
        assert!(side.bottom() >= bottom.bottom() - 1.0);
        assert!(bottom.left() >= side.right());
        harness.app.preferences.wide_bottom_panel = true;
        harness.rest();
        let (side, bottom) = (harness.rect(PROJECT), harness.rect(PROBLEMS));
        assert!(side.bottom() <= bottom.top() + 1.0);
        assert!(bottom.left() <= side.left());
        assert!(bottom.right() >= 1399.0);
        assert!(harness.editor().bottom() <= bottom.top());
        // Covering, it lies over the sides and leaves them their room.
        harness.app.panels.set_fit(PROBLEMS, Fit::Cover);
        harness.rest();
        assert_eq!(harness.rect(PROBLEMS).width(), bottom.width());
        assert!(harness.rect(PROJECT).bottom() > bottom.top());
        harness.app.panels.set_fit(PROBLEMS, Fit::Push);
        harness.app.panels.maximized = true;
        harness.rest();
        assert!(harness.rect(PROBLEMS).height() > 600.0);
        harness.app.panels.hide(PROBLEMS);
        harness.rest();
        assert!(harness.editor().height() > 600.0);
        Ok(())
    }

    #[test]
    fn a_maximized_bottom_takes_the_room_of_the_editor() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.app.panels.show(PROBLEMS);
        harness.app.panels.maximized = true;
        harness.rest();
        assert!(harness.rect(PROBLEMS).height() > 600.0);
        harness.app.panels.hide(PROBLEMS);
        harness.rest();
        assert!(harness.editor().height() > 600.0);
        Ok(())
    }
}
