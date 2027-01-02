//! The panels around the editor: where each one belongs, which are open, and how they share the
//! room at the edges of the window. How they are drawn is in `ui/tool_windows.rs`.
//!
//! Every edge has two places. A panel alone at its edge has all of it; with one in each place
//! the edge is split between them.

use crate::{Dock, Sidebar};
use egui::{Pos2, Rect};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Panel {
    Side(Sidebar),
    Agent,
    /// What the project has for HTTP requests: environments, files and history.
    Http,
    Dock(Dock),
}

impl From<Dock> for Panel {
    fn from(dock: Dock) -> Self {
        Self::Dock(dock)
    }
}

impl From<Sidebar> for Panel {
    fn from(page: Sidebar) -> Self {
        Self::Side(page)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Left,
    Right,
    Bottom,
}

/// A place for one open panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Slot {
    LeftTop,
    LeftBottom,
    BottomLeft,
    BottomRight,
    RightTop,
    RightBottom,
}

impl Slot {
    pub(crate) const ALL: [Self; 6] = [
        Self::LeftTop,
        Self::LeftBottom,
        Self::BottomLeft,
        Self::BottomRight,
        Self::RightTop,
        Self::RightBottom,
    ];

    pub(crate) fn edge(self) -> Edge {
        match self {
            Self::LeftTop | Self::LeftBottom => Edge::Left,
            Self::RightTop | Self::RightBottom => Edge::Right,
            Self::BottomLeft | Self::BottomRight => Edge::Bottom,
        }
    }

    /// Whether it is the upper or the left one of its edge.
    fn first(self) -> bool {
        matches!(self, Self::LeftTop | Self::BottomLeft | Self::RightTop)
    }

    fn at(edge: Edge, first: bool) -> Self {
        match (edge, first) {
            (Edge::Left, true) => Self::LeftTop,
            (Edge::Left, false) => Self::LeftBottom,
            (Edge::Right, true) => Self::RightTop,
            (Edge::Right, false) => Self::RightBottom,
            (Edge::Bottom, true) => Self::BottomLeft,
            (Edge::Bottom, false) => Self::BottomRight,
        }
    }

    /// The place that a panel dragged to `point` goes to. None in the middle of `content`, the
    /// room between the bars with the icons.
    pub(crate) fn under(content: Rect, point: Pos2) -> Option<Self> {
        let x = (point.x - content.left()) / content.width().max(1.0);
        let y = (point.y - content.top()) / content.height().max(1.0);
        if y > 1.0 {
            Some(Self::at(Edge::Bottom, x < 0.5))
        } else if x < 0.22 {
            Some(Self::at(Edge::Left, y < 0.5))
        } else if x > 0.78 {
            Some(Self::at(Edge::Right, y < 0.5))
        } else {
            (y > 0.65).then(|| Self::at(Edge::Bottom, x < 0.5))
        }
    }
}

/// How an open panel gets its room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Fit {
    /// The editor gets smaller.
    #[default]
    Push,
    /// The panel lies over the editor.
    Cover,
}

/// The width that the panels at the sides leave to the editor.
/// Enough for 60 characters of code.
const EDITOR: f32 = 560.0;
/// In a narrower window the agent covers the editor.
const AGENT_COVERS: f32 = 1200.0;
/// In a narrower window the panels at the left cover it too, and hide after a click elsewhere.
const LEFT_COVERS: f32 = 1000.0;
/// How high the panels at the bottom are at first.
const BOTTOM: f32 = 280.0;

/// Every panel with its name in the preferences and the place it has at first, in the order of
/// their icons.
const PANELS: [(Panel, &str, Slot); 15] = [
    (Panel::Side(Sidebar::Project), "project", Slot::LeftTop),
    (Panel::Side(Sidebar::Git), "git", Slot::LeftTop),
    (Panel::Side(Sidebar::Reviews), "reviews", Slot::LeftTop),
    (Panel::Side(Sidebar::Specs), "tasks", Slot::LeftTop),
    (Panel::Side(Sidebar::Databases), "databases", Slot::LeftTop),
    (Panel::Side(Sidebar::Scratches), "scratches", Slot::LeftTop),
    (Panel::Dock(Dock::Terminal), "terminal", Slot::BottomLeft),
    (Panel::Dock(Dock::Problems), "problems", Slot::BottomLeft),
    (Panel::Dock(Dock::History), "history", Slot::BottomLeft),
    (Panel::Dock(Dock::Tests), "tests", Slot::BottomLeft),
    (Panel::Dock(Dock::Debug), "debug", Slot::BottomLeft),
    (Panel::Dock(Dock::Run), "run", Slot::BottomLeft),
    (Panel::Dock(Dock::Search), "search", Slot::BottomLeft),
    (Panel::Dock(Dock::Usages), "usages", Slot::BottomLeft),
    (Panel::Agent, "agent", Slot::RightTop),
];

/// What tests, requests and queries gave.
pub(crate) const RESULTS: Panel = Panel::Dock(Dock::Tests);
/// The commits and the branches.
pub(crate) const HISTORY: Panel = Panel::Dock(Dock::History);
/// Databases, Elasticsearch and what the project has for HTTP requests.
pub(crate) const DATA: Panel = Panel::Side(Sidebar::Databases);

/// The panels that share one place, one button and one header, as the tabs of it. The first one
/// stands for all of them: only it is in [`PANELS`].
const GROUPS: [&[Panel]; 3] = [
    &[
        RESULTS,
        Panel::Dock(Dock::Http),
        Panel::Dock(Dock::Elasticsearch),
        Panel::Dock(Dock::Sql),
    ],
    &[HISTORY, Panel::Dock(Dock::Branches)],
    &[DATA, Panel::Http],
];

/// The panel that stands for the group this one is in, or the panel itself.
fn home(panel: Panel) -> Panel {
    let group = GROUPS.iter().find(|group| group.contains(&panel));
    group.map_or(panel, |group| group[0])
}

/// The tabs of the panel that a group shares.
pub(crate) fn tabs_of(panel: Panel) -> &'static [Panel] {
    let home = home(panel);
    let group = GROUPS.iter().find(|group| group[0] == home);
    group.copied().unwrap_or_default()
}

/// What the person set for one panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Setup {
    pub(crate) panel: Panel,
    pub(crate) slot: Slot,
    pub(crate) fit: Fit,
    /// A click elsewhere closes it.
    pub(crate) auto_hide: bool,
}

/// How large the edges are, in points, and how they are split.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Sizes {
    /// None until it is changed: then it depends on the panel.
    left: Option<f32>,
    right: Option<f32>,
    bottom: f32,
    /// The first place's share of the left, the right and the bottom edge.
    splits: [f32; 3],
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            left: None,
            right: None,
            bottom: BOTTOM,
            splits: [0.5; 3],
        }
    }
}

/// The panels as the preferences have them. A name that this version does not know is skipped,
/// and a panel that is not there has its first place.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Saved {
    panels: Vec<SavedPanel>,
    sizes: Sizes,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct SavedPanel {
    name: String,
    slot: Slot,
    #[serde(default)]
    fit: Fit,
    #[serde(default)]
    auto_hide: bool,
}

/// The panels of the window.
#[derive(Clone, Debug)]
pub(crate) struct ToolWindows {
    /// In the order of their icons.
    setups: Vec<Setup>,
    sizes: Sizes,
    /// Of a group, the panel that stands for it.
    open: Vec<Panel>,
    /// The tabs in front of the groups whose first tab is not.
    fronts: Vec<Panel>,
    /// What was open at the bottom when it was last closed.
    last_bottom: Vec<Panel>,
    /// The bottom edge takes all the room of the editor.
    pub(crate) maximized: bool,
    /// The width of the window.
    window: f32,
}

impl Default for ToolWindows {
    fn default() -> Self {
        Self::restored(&Saved::default())
    }
}

/// A share or a size read from a file, or the usual one if it makes no sense.
fn sane(value: f32, usual: f32) -> f32 {
    if value.is_finite() { value } else { usual }
}

impl ToolWindows {
    pub(crate) fn restored(saved: &Saved) -> Self {
        let mut setups: Vec<Setup> = Vec::new();
        for entry in &saved.panels {
            // Its name before it had the output of what ran.
            let name = match entry.name.as_str() {
                "make" => "run",
                name => name,
            };
            let known = PANELS.iter().find(|(_, known, _)| *known == name);
            if let Some((panel, ..)) = known
                && !setups.iter().any(|setup| setup.panel == *panel)
            {
                setups.push(Setup {
                    panel: *panel,
                    slot: entry.slot,
                    fit: entry.fit,
                    auto_hide: entry.auto_hide,
                });
            }
        }
        for (panel, _, slot) in PANELS {
            if !setups.iter().any(|setup| setup.panel == panel) {
                setups.push(Setup {
                    panel,
                    slot,
                    fit: Fit::Push,
                    auto_hide: false,
                });
            }
        }
        let mut sizes = saved.sizes;
        sizes.left = sizes.left.filter(|size| size.is_finite());
        sizes.right = sizes.right.filter(|size| size.is_finite());
        sizes.bottom = sane(sizes.bottom, BOTTOM);
        sizes.splits = sizes.splits.map(|split| sane(split, 0.5).clamp(0.1, 0.9));
        let mut windows = Self {
            setups,
            sizes,
            open: Vec::new(),
            fronts: Vec::new(),
            last_bottom: Vec::new(),
            maximized: false,
            window: f32::INFINITY,
        };
        windows.show(Sidebar::Project);
        windows
    }

    pub(crate) fn saved(&self) -> Saved {
        let name = |panel| PANELS.iter().find(|(other, ..)| *other == panel);
        Saved {
            panels: self
                .setups
                .iter()
                .filter_map(|setup| {
                    Some(SavedPanel {
                        name: name(setup.panel)?.1.to_owned(),
                        slot: setup.slot,
                        fit: setup.fit,
                        auto_hide: setup.auto_hide,
                    })
                })
                .collect(),
            sizes: self.sizes,
        }
    }

    /// Puts every panel back to its first place, with its first size. What is open stays open
    /// where there is room for it.
    pub(crate) fn reset(&mut self) {
        let open = std::mem::take(&mut self.open);
        *self = Self {
            open: Vec::new(),
            fronts: std::mem::take(&mut self.fronts),
            window: self.window,
            ..Self::restored(&Saved::default())
        };
        for panel in open {
            self.open(panel);
        }
    }

    pub(crate) fn setup(&self, panel: Panel) -> Setup {
        let panel = home(panel);
        let found = self.setups.iter().find(|setup| setup.panel == panel);
        found.copied().unwrap_or(Setup {
            panel,
            slot: Slot::BottomLeft,
            fit: Fit::Push,
            auto_hide: false,
        })
    }

    pub(crate) fn set_window(&mut self, width: f32) {
        self.window = width;
    }

    /// How a panel gets its room now: as the person set it, unless the window is too narrow.
    pub(crate) fn fit(&self, panel: Panel) -> Fit {
        let setup = self.setup(panel);
        let side = setup.slot.edge();
        let agent = panel == Panel::Agent && side != Edge::Bottom && self.window < AGENT_COVERS;
        if agent || (side == Edge::Left && self.window < LEFT_COVERS) {
            return Fit::Cover;
        }
        setup.fit
    }

    /// Whether a click elsewhere closes a panel.
    pub(crate) fn hides(&self, panel: Panel) -> bool {
        let setup = self.setup(panel);
        setup.auto_hide || (setup.slot.edge() == Edge::Left && self.window < LEFT_COVERS)
    }

    fn setup_mut(&mut self, panel: Panel) -> Option<&mut Setup> {
        let panel = home(panel);
        self.setups.iter_mut().find(|setup| setup.panel == panel)
    }

    /// The panels with an icon at this place, in order.
    pub(crate) fn icons(&self, slot: Slot) -> Vec<Panel> {
        let here = self.setups.iter().filter(|setup| setup.slot == slot);
        here.map(|setup| setup.panel).collect()
    }

    /// Whether a panel is on screen: of a group, also whether its tab is in front.
    pub(crate) fn shows(&self, panel: impl Into<Panel>) -> bool {
        let panel = panel.into();
        self.is_there(panel) && self.front(panel) == panel
    }

    /// Whether a panel, or the group that it is in, is open.
    pub(crate) fn is_there(&self, panel: Panel) -> bool {
        self.open.contains(&home(panel))
    }

    /// The tab in front of the group that a panel is in. Elsewhere the panel itself.
    pub(crate) fn front(&self, panel: Panel) -> Panel {
        let home = home(panel);
        let mut fronts = self.fronts.iter().copied();
        let front = fronts.find(|front| self::home(*front) == home);
        front.unwrap_or(home)
    }

    /// Puts a tab in front of its group, which stays open or closed.
    pub(crate) fn bring(&mut self, panel: Panel) {
        self.fronts.retain(|front| home(*front) != home(panel));
        if home(panel) != panel {
            self.fronts.push(panel);
        }
    }

    /// The panel that is open at a place.
    pub(crate) fn open_at(&self, slot: Slot) -> Option<Panel> {
        let mut open = self.open.iter().copied();
        open.find(|panel| self.setup(*panel).slot == slot)
    }

    /// The open panels at an edge that get their room this way, the first place before the other.
    pub(crate) fn at(&self, edge: Edge, fit: Fit) -> Vec<Panel> {
        [true, false]
            .into_iter()
            .filter_map(|first| self.open_at(Slot::at(edge, first)))
            .filter(|panel| self.fit(*panel) == fit)
            .collect()
    }

    /// Opens a panel at its place, instead of the one that is open there.
    /// Of a group it opens the panel that they share, with this tab in front.
    pub(crate) fn show(&mut self, panel: impl Into<Panel>) {
        let panel = panel.into();
        self.bring(panel);
        self.open(panel);
    }

    /// The same without choosing the tab of a group.
    pub(crate) fn open(&mut self, panel: Panel) {
        let panel = home(panel);
        if self.open.contains(&panel) {
            return;
        }
        if let Some(other) = self.open_at(self.setup(panel).slot) {
            self.close(other);
        }
        self.open.push(panel);
    }

    /// Opens a panel that a new project starts with, unless it was moved to a side: there it would
    /// take the place of the project's files.
    pub(crate) fn show_at_bottom(&mut self, dock: Dock) {
        if self.setup(dock.into()).slot.edge() == Edge::Bottom {
            self.show(dock);
        }
    }

    /// Closes a panel. A tab of a group closes it only while it is in front.
    pub(crate) fn hide(&mut self, panel: impl Into<Panel>) {
        let panel = panel.into();
        if self.shows(panel) {
            self.close(panel);
        }
    }

    /// Closes a panel, or the group that it is in.
    pub(crate) fn close(&mut self, panel: Panel) {
        let panel = home(panel);
        if self.is_there(panel) && self.setup(panel).slot.edge() == Edge::Bottom {
            self.last_bottom = vec![panel];
        }
        self.open.retain(|open| *open != panel);
    }

    /// Opens or closes a panel; whether it is open now.
    pub(crate) fn toggle(&mut self, panel: impl Into<Panel>) -> bool {
        let panel = panel.into();
        if self.shows(panel) {
            self.hide(panel);
            return false;
        }
        self.show(panel);
        true
    }

    pub(crate) fn is_open(&self, edge: Edge) -> bool {
        let mut open = self.open.iter();
        open.any(|panel| self.setup(*panel).slot.edge() == edge)
    }

    /// Closes what is open at the bottom, to be opened again by [`Self::toggle_bottom`].
    pub(crate) fn hide_bottom(&mut self) {
        let (bottom, rest) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|panel| self.setup(*panel).slot.edge() == Edge::Bottom);
        self.open = rest;
        self.last_bottom = bottom;
    }

    /// Closes what is open at the bottom, or opens what was there last: at first the terminal.
    pub(crate) fn toggle_bottom(&mut self) {
        if self.is_open(Edge::Bottom) {
            self.hide_bottom();
            return;
        }
        let mut last = std::mem::take(&mut self.last_bottom);
        last.retain(|panel| self.setup(*panel).slot.edge() == Edge::Bottom);
        if last.is_empty() {
            last.push(Dock::Terminal.into());
        }
        for panel in last {
            self.open(panel);
        }
    }

    /// Gives a panel another place, with its icon before that of another one or as the last.
    /// An open panel stays open there.
    pub(crate) fn move_to(&mut self, panel: Panel, slot: Slot, before: Option<Panel>) {
        // The panels that share a place move together.
        let panel = home(panel);
        if before == Some(panel) {
            return;
        }
        let Some(at) = self.setups.iter().position(|setup| setup.panel == panel) else {
            return;
        };
        let open = self.is_there(panel);
        self.close(panel);
        let mut setup = self.setups.remove(at);
        setup.slot = slot;
        let to = before
            .and_then(|other| self.setups.iter().position(|setup| setup.panel == other))
            .unwrap_or(self.setups.len());
        self.setups.insert(to, setup);
        if open {
            self.open(panel);
        }
    }

    pub(crate) fn set_fit(&mut self, panel: Panel, fit: Fit) {
        if let Some(setup) = self.setup_mut(panel) {
            setup.fit = fit;
        }
    }

    pub(crate) fn set_auto_hide(&mut self, panel: Panel, auto_hide: bool) {
        if let Some(setup) = self.setup_mut(panel) {
            setup.auto_hide = auto_hide;
        }
    }

    /// How far an edge reaches into the window, which has this much room across it.
    pub(crate) fn size(&self, edge: Edge, room: f32) -> f32 {
        let open = |fit| self.at(edge, fit);
        let panels: Vec<Panel> = open(Fit::Push)
            .into_iter()
            .chain(open(Fit::Cover))
            .collect();
        if edge == Edge::Bottom {
            let most = (room - 120.0).max(100.0);
            return self.sizes.bottom.clamp(100.0, most).min(room);
        }
        let largest = |size: fn(Panel, f32) -> f32| {
            let sizes = panels.iter().map(|panel| size(*panel, room));
            sizes.fold(0.0, f32::max)
        };
        let set = match edge {
            Edge::Left => self.sizes.left,
            _ => self.sizes.right,
        };
        let least = largest(|panel, _| least_width(panel));
        let size = set.unwrap_or_else(|| largest(usual_width));
        size.clamp(least, (room * 0.6).max(least)).min(room)
    }

    /// How far the panels that push the editor reach in from a side. Both sides get narrower
    /// before the editor has too little room between them.
    pub(crate) fn pushed_width(&self, edge: Edge, room: f32) -> f32 {
        let size = self.size(edge, room);
        let other = if edge == Edge::Left {
            Edge::Right
        } else {
            Edge::Left
        };
        if self.at(other, Fit::Push).is_empty() {
            return size;
        }
        let both = size + self.size(other, room);
        let most = (room - EDITOR).max(0.0);
        if both <= most {
            return size;
        }
        let panels = self.at(edge, Fit::Push);
        let least = panels.into_iter().map(least_width).fold(0.0, f32::max);
        (size * most / both).max(least)
    }

    pub(crate) fn set_size(&mut self, edge: Edge, size: f32) {
        match edge {
            Edge::Left => self.sizes.left = Some(size),
            Edge::Right => self.sizes.right = Some(size),
            Edge::Bottom => self.sizes.bottom = size,
        }
    }

    /// Puts an edge back to its first size.
    pub(crate) fn reset_size(&mut self, edge: Edge) {
        match edge {
            Edge::Left => self.sizes.left = None,
            Edge::Right => self.sizes.right = None,
            Edge::Bottom => self.sizes.bottom = BOTTOM,
        }
    }

    fn split_mut(&mut self, edge: Edge) -> &mut f32 {
        let [left, right, bottom] = &mut self.sizes.splits;
        match edge {
            Edge::Left => left,
            Edge::Right => right,
            Edge::Bottom => bottom,
        }
    }

    pub(crate) fn split(&self, edge: Edge) -> f32 {
        let [left, right, bottom] = self.sizes.splits;
        match edge {
            Edge::Left => left,
            Edge::Right => right,
            Edge::Bottom => bottom,
        }
    }

    /// Moves the line between the two panels in `area`, all of an edge, to the pointer.
    pub(crate) fn drag_split(&mut self, edge: Edge, area: Rect, pointer: Pos2) {
        let share = if edge == Edge::Bottom {
            (pointer.x - area.left()) / area.width().max(1.0)
        } else {
            (pointer.y - area.top()) / area.height().max(1.0)
        };
        *self.split_mut(edge) = share.clamp(0.1, 0.9);
    }

    /// The part of an edge's `area` that a place has when the edge is split.
    pub(crate) fn half(&self, slot: Slot, area: Rect) -> Rect {
        let edge = slot.edge();
        let share = self.split(edge);
        let (first, second) = if edge == Edge::Bottom {
            area.split_left_right_at_fraction(share)
        } else {
            area.split_top_bottom_at_fraction(share)
        };
        if slot.first() { first } else { second }
    }

    /// Where a panel lies over `area`, the edge it belongs to: beside what is open at the other
    /// place of the edge, or on all of it.
    pub(crate) fn cover(&self, slot: Slot, area: Rect) -> Rect {
        let other = Slot::at(slot.edge(), !slot.first());
        if self.open_at(other).is_some() {
            self.half(slot, area)
        } else {
            area
        }
    }
}

/// The least width in which a panel can be used.
fn least_width(panel: Panel) -> f32 {
    match panel {
        Panel::Side(_) => 212.0,
        Panel::Agent => 285.0,
        Panel::Http => 200.0,
        Panel::Dock(_) => 244.0,
    }
}

/// The width a panel has at a side until it is changed, in a window with this much room.
fn usual_width(panel: Panel, room: f32) -> f32 {
    match panel {
        Panel::Side(_) => (room * 0.174).clamp(224.0, 260.0),
        Panel::Agent => (room * 0.305).clamp(320.0, 420.0),
        Panel::Http => 244.0,
        Panel::Dock(_) => (room * 0.3).clamp(280.0, 480.0),
    }
}

/// The strip of `content` at an edge that reaches this far into it.
pub(crate) fn strip(content: Rect, edge: Edge, size: f32) -> Rect {
    match edge {
        Edge::Left => content.split_left_right_at_x(content.left() + size).0,
        Edge::Right => content.split_left_right_at_x(content.right() - size).1,
        Edge::Bottom => content.split_top_bottom_at_y(content.bottom() - size).1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    const TERMINAL: Dock = Dock::Terminal;
    const PROJECT: Panel = Panel::Side(Sidebar::Project);
    const GIT: Panel = Panel::Side(Sidebar::Git);

    #[test]
    fn a_place_shows_one_panel_and_an_edge_two() {
        let mut windows = ToolWindows::default();
        windows.show(GIT);
        assert!(!windows.shows(PROJECT), "both are at the top left");
        windows.move_to(PROJECT, Slot::LeftBottom, None);
        windows.show(PROJECT);
        assert_eq!(windows.at(Edge::Left, Fit::Push), [GIT, PROJECT]);
        windows.set_fit(GIT, Fit::Cover);
        assert_eq!(windows.at(Edge::Left, Fit::Push), [PROJECT]);
        let area = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 600.0));
        assert_eq!(windows.cover(Slot::LeftTop, area).height(), 300.0);
        windows.hide(PROJECT);
        assert_eq!(windows.cover(Slot::LeftTop, area), area);
    }

    #[test]
    fn a_moved_panel_stays_open_and_its_icon_goes_before_another() {
        let mut windows = ToolWindows::default();
        windows.show(TERMINAL);
        windows.move_to(TERMINAL.into(), Slot::LeftTop, Some(GIT));
        assert!(windows.shows(TERMINAL));
        assert!(!windows.shows(PROJECT), "its place was taken");
        assert!(!windows.is_open(Edge::Bottom));
        let icons = windows.icons(Slot::LeftTop);
        assert_eq!(icons[..3], [PROJECT, TERMINAL.into(), GIT]);
        windows.move_to(GIT, Slot::LeftTop, Some(GIT));
        assert_eq!(windows.icons(Slot::LeftTop), icons);
        windows.reset();
        assert!(windows.shows(TERMINAL) && windows.is_open(Edge::Bottom));
    }

    #[test]
    fn the_panels_that_share_a_place_move_together() {
        let mut windows = ToolWindows::default();
        windows.show(Dock::Http);
        windows.move_to(Dock::Http.into(), Slot::RightBottom, None);
        windows.set_fit(Dock::Http.into(), Fit::Cover);
        assert!(windows.shows(Dock::Http));
        for dock in [Dock::Http, Dock::Sql, Dock::Tests] {
            let setup = windows.setup(dock.into());
            assert_eq!((setup.slot, setup.fit), (Slot::RightBottom, Fit::Cover));
        }
    }

    #[test]
    fn the_bottom_closes_and_opens_as_a_whole() {
        let mut windows = ToolWindows::default();
        windows.toggle_bottom();
        assert!(windows.shows(TERMINAL));
        windows.move_to(Dock::Problems.into(), Slot::BottomRight, None);
        windows.show(Dock::Problems);
        windows.toggle_bottom();
        assert!(!windows.is_open(Edge::Bottom));
        assert!(windows.shows(PROJECT), "only the bottom");
        windows.toggle_bottom();
        assert!(windows.shows(TERMINAL) && windows.shows(Dock::Problems));
    }

    #[test]
    fn the_preferences_keep_places_and_survive_other_versions() {
        let mut windows = ToolWindows::default();
        windows.move_to(TERMINAL.into(), Slot::RightBottom, None);
        windows.set_fit(TERMINAL.into(), Fit::Cover);
        windows.set_auto_hide(TERMINAL.into(), true);
        windows.set_size(Edge::Left, 300.0);
        let json = serde_json::to_string(&windows.saved()).expect("plain data");
        let saved: Saved = serde_json::from_str(&json).expect("the same data");
        let again = ToolWindows::restored(&saved);
        assert_eq!(again.setup(TERMINAL.into()), windows.setup(TERMINAL.into()));
        assert_eq!(again.size(Edge::Left, 1500.0), 300.0);

        let other = r#"{"panels": [{"name": "telepathy", "slot": "left_top"},
            {"name": "git", "slot": "right_top"}, {"name": "git", "slot": "left_top"}]}"#;
        let saved: Saved = serde_json::from_str(other).expect("valid data");
        let windows = ToolWindows::restored(&saved);
        assert_eq!(windows.setups.len(), PANELS.len());
        assert_eq!(windows.setup(GIT).slot, Slot::RightTop);
    }

    #[test]
    fn the_edges_of_the_window_are_places_to_drop_at() {
        let content = Rect::from_min_size(pos2(50.0, 40.0), vec2(1000.0, 800.0));
        for (x, y, slot) in [
            (20.0, 100.0, Some(Slot::LeftTop)),
            (100.0, 700.0, Some(Slot::LeftBottom)),
            (1000.0, 100.0, Some(Slot::RightTop)),
            (1070.0, 700.0, Some(Slot::RightBottom)),
            (400.0, 700.0, Some(Slot::BottomLeft)),
            (700.0, 700.0, Some(Slot::BottomRight)),
            (60.0, 850.0, Some(Slot::BottomLeft)),
            (500.0, 300.0, None),
        ] {
            assert_eq!(Slot::under(content, pos2(x, y)), slot, "{x} {y}");
        }
    }

    #[test]
    fn a_side_leaves_room_for_the_editor() {
        let mut windows = ToolWindows::default();
        windows.set_size(Edge::Left, 5000.0);
        assert_eq!(windows.size(Edge::Left, 1000.0), 600.0);
        windows.set_size(Edge::Left, 1.0);
        assert_eq!(windows.size(Edge::Left, 1000.0), 212.0);
        windows.show(Panel::Agent);
        windows.set_size(Edge::Left, 700.0);
        windows.set_size(Edge::Right, 570.0);
        assert_eq!(windows.pushed_width(Edge::Left, 2000.0), 700.0);
        let sides = [Edge::Left, Edge::Right].map(|edge| windows.pushed_width(edge, 1300.0));
        assert!(
            (sides[0] + sides[1] - (1300.0 - EDITOR)).abs() < 0.1,
            "{sides:?}"
        );
        assert!(sides[0] > sides[1]);
        windows.set_size(Edge::Bottom, 5000.0);
        assert_eq!(windows.size(Edge::Bottom, 700.0), 580.0);
    }

    #[test]
    fn in_a_narrow_window_panels_cover_the_editor() {
        let mut windows = ToolWindows::default();
        windows.show(Panel::Agent);
        for (width, agent, project) in [
            (1400.0, Fit::Push, Fit::Push),
            (1100.0, Fit::Cover, Fit::Push),
            (950.0, Fit::Cover, Fit::Cover),
        ] {
            windows.set_window(width);
            assert_eq!(windows.fit(Panel::Agent), agent, "{width}");
            assert_eq!(windows.fit(PROJECT), project, "{width}");
            assert_eq!(windows.hides(PROJECT), project == Fit::Cover);
            assert!(!windows.hides(Panel::Agent), "a draft may be in it");
        }
        // What the person set stays for a wide window.
        assert_eq!(windows.setup(PROJECT).fit, Fit::Push);
        windows.set_size(Edge::Left, 400.0);
        windows.reset_size(Edge::Left);
        assert!(windows.size(Edge::Left, 1400.0) < 300.0);
    }
}
