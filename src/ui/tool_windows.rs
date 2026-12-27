//! The panels around the editor on screen: the bars with their icons, the room they take or
//! cover, and what is dragged and picked to arrange them.

use super::panel_icons::{PanelIcon, panel_icon};
use crate::tool_windows::{Edge, Fit, Panel, Slot, ToolWindows, strip};
use crate::{App, Color32, Context, Dock, FontId, Frame, Sidebar, Stream, Stroke, Ui, chrome, pal};
use egui::{Id, LayerId, Order, Pos2, Rect, Response, Sense, pos2, vec2};
use std::borrow::Cow;

/// How high the bar with the icons of the bottom panels is.
const BAR: f32 = 26.0;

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

/// The name of a panel.
pub(super) fn title(panel: Panel) -> Cow<'static, str> {
    match panel {
        Panel::Side(Sidebar::Project) => t!("rail.project"),
        Panel::Side(Sidebar::Git) => Cow::Borrowed("Git"),
        Panel::Side(Sidebar::Reviews) => Cow::Borrowed("PR"),
        Panel::Side(Sidebar::Specs) => t!("rail.tasks"),
        Panel::Side(Sidebar::Databases) => t!("rail.databases"),
        Panel::Side(Sidebar::Scratches) => t!("rail.scratches"),
        Panel::Side(Sidebar::Plugins) => t!("rail.plugins"),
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
fn arrange_menu(ui: &mut Ui, windows: &ToolWindows, panel: Panel) -> Option<PanelAction> {
    let setup = windows.setup(panel);
    let mut action = None;
    ui.menu_button(t!("panels.move_to"), |ui| {
        for slot in Slot::ALL {
            if ui.radio(setup.slot == slot, slot_name(slot)).clicked() {
                action = Some(PanelAction::Move(panel, slot));
            }
        }
    });
    ui.separator();
    for (fit, label) in [
        (Fit::Push, t!("panels.push")),
        (Fit::Cover, t!("panels.cover")),
    ] {
        if ui.radio(setup.fit == fit, label).clicked() {
            action = Some(PanelAction::Fit(panel, fit));
        }
    }
    let mut auto_hide = setup.auto_hide;
    if ui
        .checkbox(&mut auto_hide, t!("panels.auto_hide"))
        .clicked()
    {
        action = Some(PanelAction::AutoHide(panel, auto_hide));
    }
    ui.separator();
    if ui.button(t!("panels.reset")).clicked() {
        action = Some(PanelAction::Reset);
    }
    if windows.shows(panel) && ui.button(t!("panels.hide")).clicked() {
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
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 31.0), Sense::click());
    let label = t!("panels.options", name = title(panel));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 6.0, pal().hover);
    }
    let ink = if hovered { pal().ink } else { pal().muted };
    for step in [-4.5, 0.0, 4.5] {
        let dot = rect.center() + vec2(0.0, step);
        ui.painter().circle_filled(dot, 1.4, ink);
    }
    let response = response.on_hover_text(label);
    egui::Popup::menu(&response)
        .show(|ui| {
            own(ui);
            arrange_menu(ui, windows, panel)
        })
        .and_then(|menu| menu.inner)
}

/// The icon of a panel in one of the bars at the sides.
fn side_icon(ui: &mut Ui, app: &App, panel: Panel, icons_only: bool) -> Response {
    let dot = panel == Panel::Side(Sidebar::Git) && app.git.count() > 0;
    super::rail::rail_button(
        ui,
        app.icon_atlas.as_ref(),
        &super::rail::Look {
            icon: panel_icon(panel),
            label: &title(panel),
            selected: app.panels.shows(panel),
            dot,
            icons_only,
        },
    )
}

/// The icon of a panel in the bar at the bottom, with its name and a count.
fn bottom_icon(ui: &mut Ui, app: &App, panel: Panel) -> Response {
    let atlas = app.icon_atlas.as_ref();
    let selected = app.panels.shows(panel);
    let name = title(panel);
    let icons_only = app.preferences.navigation_icons_only && atlas.is_some();
    let ink = if selected { pal().accent } else { pal().muted };
    let text = if icons_only { "" } else { &*name };
    let label = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(12.0), ink);
    let count = (panel == Panel::Dock(Dock::Problems))
        .then(|| app.problem_counts())
        .map(|(errors, warnings)| errors + warnings)
        .filter(|count| *count > 0)
        .map(|count| {
            let ink = if pal().is_light() {
                Color32::WHITE
            } else {
                pal().base
            };
            ui.painter()
                .layout_no_wrap(count.to_string(), FontId::proportional(10.0), ink)
        });
    let gap = if icons_only { 0.0 } else { 5.0 };
    let badge = count.as_ref().map_or(0.0, |count| count.size().x + 14.0);
    let width = 30.0 + gap + label.size().x + badge;
    let (rect, response) = ui.allocate_exact_size(vec2(width, BAR - 2.0), Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &*name)
    });
    if selected || response.hovered() {
        let (tint, alpha) = if selected {
            (pal().accent, 44)
        } else {
            (pal().ink, 18)
        };
        let fill = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), alpha);
        ui.painter().rect_filled(rect, 5.0, fill);
    }
    let center = pos2(rect.left() + 15.0, rect.center().y);
    panel_icon(panel).paint(ui, atlas, center, 14.0, ink);
    let at = pos2(
        rect.left() + 24.0 + gap,
        rect.center().y - label.size().y / 2.0,
    );
    let end = at.x + label.size().x;
    ui.painter().galley(at, label, ink);
    if let Some(count) = count {
        let size = vec2(count.size().x + 8.0, 14.0);
        let badge = Rect::from_min_size(pos2(end + 4.0, rect.center().y - 7.0), size);
        ui.painter().rect_filled(badge, 7.0, pal().amber);
        let ink = pal().ink;
        ui.painter()
            .galley(badge.center() - count.size() / 2.0, count, ink);
    }
    if icons_only {
        response.on_hover_text(name)
    } else {
        response
    }
}

/// A line by which an edge is resized; it lies inside `area`, the panel's own room.
fn grab(area: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Left => area.split_left_right_at_x(area.right() - GRAB).1,
        Edge::Right => area.split_left_right_at_x(area.left() + GRAB).0,
        Edge::Bottom => area.split_top_bottom_at_y(area.top() + GRAB).0,
    }
}

impl App {
    /// The icons of the panels at one place, in the bar at a side.
    pub(super) fn slot_icons(&mut self, ui: &mut Ui, slot: Slot, icons_only: bool) {
        for panel in self.panels.icons(slot) {
            if self.has_icon(panel) {
                let response = side_icon(ui, self, panel, icons_only);
                self.icon_used(&response, panel);
            }
        }
    }

    /// Whether a panel has anything to show in this project. An open one always has its icon.
    fn has_icon(&self, panel: Panel) -> bool {
        if panel == Panel::Agent && self.tools.contains(&crate::tools::Tool::Agent) {
            return false;
        }
        let make = || {
            let targets = self.make.as_ref();
            targets.is_some_and(|targets| !targets.is_empty())
        };
        self.panels.shows(panel)
            || match panel {
                Panel::Dock(Dock::Make) => make(),
                Panel::Dock(Dock::Elasticsearch) => self.preferences.elasticsearch_enabled,
                _ => true,
            }
    }

    /// A click on an icon opens or closes its panel, a drag moves it, and a right click lists
    /// what else can be done with it.
    fn icon_used(&mut self, response: &Response, panel: Panel) {
        self.places.drawing.push((panel, response.rect));
        let mut picked = None;
        response.context_menu(|ui| picked = arrange_menu(ui, &self.panels, panel));
        let clicked = response.clicked().then_some(PanelAction::Toggle(panel));
        self.places.asked.extend(picked.or(clicked));
        if response.drag_started() {
            self.places.held = Some(panel);
        }
    }

    fn arrange_panel(&mut self, action: PanelAction) {
        match action {
            PanelAction::Toggle(panel) => {
                let open = self.panels.toggle(panel);
                if panel == Dock::Process(Stream::Terminal).into() {
                    self.shell.focus = open;
                }
                if open && panel == Dock::Tests.into() {
                    self.tests.enter();
                }
                self.git.wanted |= open
                    && matches!(
                        panel,
                        Panel::Side(Sidebar::Git) | Panel::Dock(Dock::History | Dock::Branches)
                    );
                return;
            }
            PanelAction::Hide(panel) => {
                self.panels.hide(panel);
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
        let atlas = self.icon_atlas.as_ref();
        let mut action = chrome::icon_button(ui, atlas, 11, hide, false)
            .clicked()
            .then_some(PanelAction::Hide(panel));
        action = menu_button(ui, &self.panels, panel, own).or(action);
        self.places.asked.extend(action);
    }

    /// The bar above the status bar with the icons of the bottom panels.
    pub(crate) fn bottom_bar(&mut self, root: &mut Ui) {
        self.places.icons = std::mem::take(&mut self.places.drawing);
        egui::Panel::bottom("panel-icons")
            .exact_size(BAR)
            .resizable(false)
            .frame(Frame::new().fill(pal().rail).inner_margin(1.0))
            .show(root, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.add_space(4.0);
                    // Laid out from the right, so the last one comes first.
                    for panel in self.panels.icons(Slot::BottomRight).into_iter().rev() {
                        self.bottom_icon_used(ui, panel);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("panel-icons-left")
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            // Dragging moves the icons.
                            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
                            .show(ui, |ui| {
                                // A row is no higher than its icons.
                                ui.spacing_mut().interact_size.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.add_space(4.0);
                                    for panel in self.panels.icons(Slot::BottomLeft) {
                                        self.bottom_icon_used(ui, panel);
                                    }
                                });
                            });
                    });
                });
            });
    }

    fn bottom_icon_used(&mut self, ui: &mut Ui, panel: Panel) {
        if self.has_icon(panel) {
            let response = bottom_icon(ui, self, panel);
            self.icon_used(&response, panel);
        }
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
            .filter(|(panel, rect)| {
                self.panels.setup(*panel).auto_hide && !rect.expand(GRAB).contains(at)
            })
            .map(|(panel, _)| *panel)
            .collect();
        for panel in left {
            self.panels.hide(panel);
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
            self.arrange_panel(action);
            ctx.request_repaint();
        }
    }

    /// One panel in its room.
    fn panel_in(&mut self, ui: &mut Ui, rect: Rect, panel: Panel) {
        self.places.panels.push((panel, rect));
        let builder = egui::UiBuilder::new()
            .id_salt(("panel", panel))
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min));
        let mut part = ui.new_child(builder);
        part.set_clip_rect(rect.intersect(ui.clip_rect()));
        let ctx = &ui.ctx().clone();
        match panel {
            Panel::Side(page) => {
                Frame::new()
                    .fill(pal().side)
                    .inner_margin(9.0)
                    .show(&mut part, |ui| self.sidebar_page(ui, ctx, page));
            }
            Panel::Agent => {
                part.painter().rect_filled(rect, 0.0, pal().agent);
                self.agent_panel(&mut part, ctx);
            }
            Panel::Http => self.http_side_panel(&mut part),
            Panel::Dock(dock) => {
                part.painter().rect_filled(rect, 0.0, pal().terminal);
                self.dock_panel(&mut part, ctx, dock);
            }
        }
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
            let label = painter.layout_no_wrap(name, FontId::proportional(13.0), pal().ink);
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
    let response = ui.interact(place, id, Sense::drag());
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

/// The icon that opens the settings, which are not a panel.
pub(super) const GEAR: PanelIcon = PanelIcon::Gear;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use egui::{Event, Modifiers, PointerButton};
    use std::{fs, io};

    const TERMINAL: Panel = Panel::Dock(Dock::Process(Stream::Terminal));
    const PROBLEMS: Panel = Panel::Dock(Dock::Problems);
    const BRANCHES: Panel = Panel::Dock(Dock::Branches);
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
        for panel in [BRANCHES, PROBLEMS, Panel::Http, Panel::Side(Sidebar::Git)] {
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
    fn the_icons_at_the_bottom_are_in_one_line_below_the_panels() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness
            .app
            .arrange_panel(PanelAction::Move(BRANCHES, Slot::BottomRight));
        harness.app.panels.show(PROBLEMS);
        harness.rest();
        let icon = |panel| harness.app.icon_rect(panel).expect("an icon");
        let (left, right) = (icon(PROBLEMS), icon(BRANCHES));
        assert_eq!(left.y_range(), right.y_range());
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
        harness.drag(harness.icon(PROBLEMS), harness.icon(BRANCHES));
        let icons = harness.app.panels.icons(Slot::BottomLeft);
        let at = |panel| icons.iter().position(|other| *other == panel);
        assert_eq!(at(PROBLEMS).map(|at| at + 1), at(BRANCHES));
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
            .arrange_panel(PanelAction::Move(BRANCHES, Slot::BottomRight));
        harness.app.panels.show(BRANCHES);
        harness.app.panels.show(PROBLEMS);
        harness.rest();
        let line = harness.rect(PROBLEMS).right_center();
        harness.drag(line, line - vec2(150.0, 0.0));
        let left = harness.rect(PROBLEMS);
        assert!((line.x - left.right() - 150.0).abs() < 4.0, "{left}");
        assert_eq!(left.right(), harness.rect(BRANCHES).left());
        Ok(())
    }

    #[test]
    fn the_http_panel_gets_wider_and_narrower_than_it_starts() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.app.panels.show(Panel::Http);
        harness.rest();
        let start = harness.rect(Panel::Http);
        let line = pos2(start.left() + 2.0, 400.0);
        harness.drag(line, line - vec2(150.0, 0.0));
        let wide = harness.rect(Panel::Http);
        assert!(wide.width() > start.width() + 140.0, "{wide}");
        let line = pos2(wide.left() + 2.0, 400.0);
        harness.drag(line, line + vec2(400.0, 0.0));
        let narrow = harness.rect(Panel::Http);
        assert!(narrow.width() < start.width() - 30.0, "{narrow}");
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
        harness.rest();
        harness.click(harness.icon(TESTS));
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
        assert!(bottom.right() >= harness.rect(Panel::Agent).right());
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
