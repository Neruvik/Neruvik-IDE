//! The editor's panes: a tree of splits, with the files open in each pane.
//!
//! The tree knows files only by their paths. The documents, and the order of their tabs, are
//! the app's; [`Panes::keep`] and [`Panes::add`] bring the tree up to date with them.

use egui::{Pos2, Rect, vec2};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The space between two panes, where their sizes are dragged.
const GAP: f32 = 5.0;

/// A pane gets no narrower or lower than this while there is room for it.
const LEAST: egui::Vec2 = vec2(160.0, 120.0);

/// Tells the panes of a session apart. The number of a closed pane is not used again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct PaneId(u32);

impl PaneId {
    /// The pane that is there before any split.
    pub(crate) const FIRST: Self = Self(0);
}

/// Where a split puts the new pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Right,
    Down,
}

/// A side of a pane, where a tab can be dropped to split it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    pub(crate) fn direction(self) -> Direction {
        match self {
            Self::Left | Self::Right => Direction::Right,
            Self::Up | Self::Down => Direction::Down,
        }
    }

    /// The half of `area` on this side.
    pub(crate) fn half(self, area: Rect) -> Rect {
        let center = area.center();
        match self {
            Self::Left => area.split_left_right_at_x(center.x).0,
            Self::Right => area.split_left_right_at_x(center.x).1,
            Self::Up => area.split_top_bottom_at_y(center.y).0,
            Self::Down => area.split_top_bottom_at_y(center.y).1,
        }
    }

    /// The side of `area` that a point is close to: the outer quarter of it. None in the
    /// middle.
    pub(crate) fn near(area: Rect, point: Pos2) -> Option<Self> {
        let x = (point.x - area.left()) / area.width().max(1.0);
        let y = (point.y - area.top()) / area.height().max(1.0);
        [
            (Self::Left, x),
            (Self::Right, 1.0 - x),
            (Self::Up, y),
            (Self::Down, 1.0 - y),
        ]
        .into_iter()
        .filter(|(_, distance)| *distance < 0.25)
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(side, _)| side)
    }
}

/// Where a dragged tab goes when it is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drop {
    /// To the tabs of a pane.
    Into(PaneId),
    /// To a new pane on a side of this one.
    Beside(PaneId, Side),
}

/// One pane: the files that have a tab in it, and the one in front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pane {
    id: PaneId,
    files: Vec<PathBuf>,
    front: Option<PathBuf>,
    /// Those of the files that this pane shows rendered instead of their text.
    previews: Vec<PathBuf>,
}

impl Pane {
    fn empty(id: PaneId) -> Self {
        Self {
            id,
            files: Vec::new(),
            front: None,
            previews: Vec::new(),
        }
    }

    pub(crate) fn id(&self) -> PaneId {
        self.id
    }

    pub(crate) fn has(&self, path: &Path) -> bool {
        self.files.iter().any(|file| file == path)
    }

    pub(crate) fn front(&self) -> Option<&Path> {
        self.front.as_deref()
    }

    /// Whether the pane shows this file rendered.
    pub(crate) fn previews(&self, path: &Path) -> bool {
        self.previews.iter().any(|file| file == path)
    }

    /// Shows a file of the pane rendered, or its text again.
    pub(crate) fn set_preview(&mut self, path: &Path, preview: bool) {
        self.previews.retain(|file| file != path);
        if preview && self.has(path) {
            self.previews.push(path.to_path_buf());
        }
    }

    /// Puts a file in front, with a tab if it has none here.
    pub(crate) fn show(&mut self, path: &Path) {
        if !self.has(path) {
            self.files.push(path.to_path_buf());
        }
        self.front = Some(path.to_path_buf());
    }

    /// Takes a file's tab away. If it was in front, `next` comes there.
    pub(crate) fn remove(&mut self, path: &Path, next: Option<&Path>) {
        self.files.retain(|file| file != path);
        if self.front.as_deref() == Some(path) {
            self.front = next.map(Path::to_path_buf);
        }
        self.settle();
    }

    /// A pane with files has one of them in front, and renders only files it has.
    fn settle(&mut self) {
        let files = &self.files;
        self.previews.retain(|file| files.contains(file));
        if !self.front.as_deref().is_some_and(|front| self.has(front)) {
            self.front = self.files.last().cloned();
        }
    }
}

#[derive(Clone, Debug)]
struct Split {
    /// The same number as the pane that the split made.
    id: PaneId,
    direction: Direction,
    /// The first part's share of the room.
    ratio: f32,
    parts: [Node; 2],
}

#[derive(Clone, Debug)]
enum Node {
    Pane(Pane),
    Split(Box<Split>),
}

/// The line between the two parts of a split, by which their sizes are changed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Handle {
    split: PaneId,
    pub(crate) direction: Direction,
    pub(crate) rect: Rect,
    /// The room of both parts.
    area: Rect,
}

impl Handle {
    pub(crate) fn id(&self) -> egui::Id {
        egui::Id::unique(("pane-handle", self.split.0))
    }
}

/// Where the panes are drawn.
#[derive(Clone, Debug, Default)]
pub(crate) struct Areas {
    pub(crate) panes: Vec<(PaneId, Rect)>,
    pub(crate) handles: Vec<Handle>,
}

/// The panes of the workbench. There is always one, and one of them has the focus: commands
/// act on the file in front of it.
#[derive(Clone, Debug)]
pub(crate) struct Panes {
    root: Node,
    focused: PaneId,
    next: u32,
    /// The pane with the tabs of the open tools. It stays without files too.
    tools: Option<PaneId>,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            root: Node::Pane(Pane::empty(PaneId::FIRST)),
            focused: PaneId::FIRST,
            next: 1,
            tools: None,
        }
    }
}

impl Node {
    fn walk<'a>(&'a self, panes: &mut Vec<&'a Pane>) {
        match self {
            Self::Pane(pane) => panes.push(pane),
            Self::Split(split) => split.parts.iter().for_each(|part| part.walk(panes)),
        }
    }

    fn walk_mut<'a>(&'a mut self, panes: &mut Vec<&'a mut Pane>) {
        match self {
            Self::Pane(pane) => panes.push(pane),
            Self::Split(split) => split.parts.iter_mut().for_each(|part| part.walk_mut(panes)),
        }
    }

    fn find_mut(&mut self, id: PaneId) -> Option<&mut Self> {
        match self {
            Self::Pane(pane) => (pane.id == id).then_some(self),
            Self::Split(split) => {
                let [first, second] = &mut split.parts;
                first.find_mut(id).or_else(|| second.find_mut(id))
            }
        }
    }

    fn split_mut(&mut self, id: PaneId) -> Option<&mut Split> {
        let Self::Split(split) = self else {
            return None;
        };
        if split.id == id {
            return Some(split);
        }
        split.parts.iter_mut().find_map(|part| part.split_mut(id))
    }

    /// The pane at this end of the node: the first one, or the last.
    fn end(&self, first: bool) -> PaneId {
        match self {
            Self::Pane(pane) => pane.id,
            Self::Split(split) => split.parts[usize::from(!first)].end(first),
        }
    }

    /// The pane that is next to this one in its split, and takes over its room.
    fn heir(&self, id: PaneId) -> Option<PaneId> {
        let Self::Split(split) = self else {
            return None;
        };
        let [first, second] = &split.parts;
        let is = |node: &Self| matches!(node, Self::Pane(pane) if pane.id == id);
        if is(first) {
            Some(second.end(true))
        } else if is(second) {
            Some(first.end(false))
        } else {
            first.heir(id).or_else(|| second.heir(id))
        }
    }

    /// The node with the pane gone, and the other part of its split in the split's place.
    fn without(self, id: PaneId) -> Option<Self> {
        match self {
            Self::Pane(pane) => (pane.id != id).then_some(Self::Pane(pane)),
            Self::Split(split) => {
                let Split {
                    id: own,
                    direction,
                    ratio,
                    parts: [first, second],
                } = *split;
                match (first.without(id), second.without(id)) {
                    (Some(first), Some(second)) => Some(Self::Split(Box::new(Split {
                        id: own,
                        direction,
                        ratio,
                        parts: [first, second],
                    }))),
                    (one, other) => one.or(other),
                }
            }
        }
    }

    fn lay_out(&self, area: Rect, areas: &mut Areas) {
        match self {
            Self::Pane(pane) => areas.panes.push((pane.id, area)),
            Self::Split(split) => {
                let (first, handle, second) = divide(area, split.direction, split.ratio);
                areas.handles.push(Handle {
                    split: split.id,
                    direction: split.direction,
                    rect: handle,
                    area,
                });
                split.parts[0].lay_out(first, areas);
                split.parts[1].lay_out(second, areas);
            }
        }
    }
}

/// The two parts of a split and the gap between them.
fn divide(area: Rect, direction: Direction, ratio: f32) -> (Rect, Rect, Rect) {
    let (length, least) = match direction {
        Direction::Right => (area.width(), LEAST.x),
        Direction::Down => (area.height(), LEAST.y),
    };
    let room = (length - GAP).max(0.0);
    let least = least.min(room / 2.0);
    let first = (room * ratio).clamp(least, room - least).round();
    match direction {
        Direction::Right => {
            let (left, rest) = area.split_left_right_at_x(area.left() + first);
            let (gap, right) = rest.split_left_right_at_x(rest.left() + GAP);
            (left, gap, right)
        }
        Direction::Down => {
            let (top, rest) = area.split_top_bottom_at_y(area.top() + first);
            let (gap, bottom) = rest.split_top_bottom_at_y(rest.top() + GAP);
            (top, gap, bottom)
        }
    }
}

/// Whether both parts of `area` split this way are large enough to work in.
pub(crate) fn has_room(area: Rect, direction: Direction) -> bool {
    match direction {
        Direction::Right => area.width() >= LEAST.x * 2.0 + GAP,
        Direction::Down => area.height() >= LEAST.y * 2.0 + GAP,
    }
}

impl Panes {
    /// The panes from left to right and from top to bottom.
    pub(crate) fn all(&self) -> Vec<&Pane> {
        let mut panes = Vec::new();
        self.root.walk(&mut panes);
        panes
    }

    fn all_mut(&mut self) -> Vec<&mut Pane> {
        let mut panes = Vec::new();
        self.root.walk_mut(&mut panes);
        panes
    }

    pub(crate) fn is_split(&self) -> bool {
        matches!(self.root, Node::Split(_))
    }

    pub(crate) fn get(&self, id: PaneId) -> Option<&Pane> {
        self.all().into_iter().find(|pane| pane.id == id)
    }

    pub(crate) fn get_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.all_mut().into_iter().find(|pane| pane.id == id)
    }

    pub(crate) fn focused(&self) -> PaneId {
        self.focused
    }

    /// The file in front of the pane with the focus.
    pub(crate) fn front(&self) -> Option<&Path> {
        self.get(self.focused)?.front()
    }

    /// Whether the file is in front of any pane.
    pub(crate) fn shows(&self, path: &Path) -> bool {
        self.all().iter().any(|pane| pane.front() == Some(path))
    }

    /// Whether a pane other than this one has a tab of the file.
    pub(crate) fn elsewhere(&self, id: PaneId, path: &Path) -> bool {
        self.all()
            .iter()
            .any(|pane| pane.id != id && pane.has(path))
    }

    /// Whether the pane with the focus shows the file in front of it rendered.
    pub(crate) fn previewing(&self) -> bool {
        self.get(self.focused)
            .is_some_and(|pane| pane.front().is_some_and(|front| pane.previews(front)))
    }

    /// The pane that has this file's text in front.
    pub(crate) fn source(&self, path: &Path) -> Option<PaneId> {
        self.all()
            .into_iter()
            .find(|pane| pane.front() == Some(path) && !pane.previews(path))
            .map(|pane| pane.id)
    }

    pub(crate) fn focus(&mut self, id: PaneId) {
        if self.get(id).is_some() {
            self.focused = id;
        }
    }

    /// The pane this many steps after the one with the focus, around the end.
    pub(crate) fn step(&self, forward: bool) -> PaneId {
        let panes = self.all();
        let at = panes
            .iter()
            .position(|pane| pane.id == self.focused)
            .unwrap_or(0);
        let step = if forward { 1 } else { panes.len() - 1 };
        panes[(at + step) % panes.len()].id
    }

    /// Puts a file in front of the pane with the focus.
    pub(crate) fn show(&mut self, path: &Path) {
        if let Some(pane) = self.get_mut(self.focused) {
            pane.show(path);
        }
    }

    /// Splits the pane with the focus: the new one shows the same file and takes the focus.
    pub(crate) fn split(&mut self, direction: Direction) {
        let side = match direction {
            Direction::Right => Side::Right,
            Direction::Down => Side::Down,
        };
        let front = self.front().map(Path::to_path_buf);
        let preview = self.previewing();
        self.split_at(self.focused, side, front.as_deref());
        if let (Some(front), Some(pane)) = (front, self.get_mut(self.focused)) {
            pane.set_preview(&front, preview);
        }
    }

    /// Splits a pane: the new one is on this side of it, shows the file and takes the focus.
    pub(crate) fn split_at(&mut self, pane: PaneId, side: Side, file: Option<&Path>) {
        let id = PaneId(self.next);
        let Some(node) = self.root.find_mut(pane) else {
            return;
        };
        let mut new = Pane::empty(id);
        if let Some(file) = file {
            new.show(file);
        }
        let old = std::mem::replace(node, Node::Pane(Pane::empty(id)));
        let new = Node::Pane(new);
        *node = Node::Split(Box::new(Split {
            id,
            direction: side.direction(),
            ratio: 0.5,
            parts: match side {
                Side::Left | Side::Up => [new, old],
                Side::Right | Side::Down => [old, new],
            },
        }));
        self.next += 1;
        self.focused = id;
    }

    /// Closes a pane. Its tabs go to the pane that takes over its room, and so does the
    /// focus. The only pane stays.
    pub(crate) fn close(&mut self, id: PaneId) {
        let Some(heir) = self.root.heir(id) else {
            return;
        };
        let closed = self.get(id).cloned();
        if let (Some(closed), Some(pane)) = (closed, self.get_mut(heir)) {
            for file in &closed.files {
                if !pane.has(file) {
                    pane.files.push(file.clone());
                    pane.set_preview(file, closed.previews(file));
                }
            }
            pane.settle();
        }
        let root = std::mem::replace(&mut self.root, Node::Pane(Pane::empty(id)));
        if let Some(root) = root.without(id) {
            self.root = root;
        }
        if self.focused == id {
            self.focused = heir;
        }
        if self.tools == Some(id) {
            self.tools = Some(heir);
        }
    }

    /// The pane with the tools, while there are any.
    pub(crate) fn tools(&self) -> Option<PaneId> {
        self.tools
    }

    pub(crate) fn set_tools(&mut self, pane: Option<PaneId>) {
        self.tools = pane.filter(|pane| self.get(*pane).is_some());
    }

    /// Closes the panes without files and tools.
    pub(crate) fn close_empty(&mut self) {
        while self.is_split() {
            let empty = self
                .all()
                .into_iter()
                .find(|pane| pane.files.is_empty() && self.tools != Some(pane.id));
            let Some(id) = empty.map(|pane| pane.id) else {
                return;
            };
            self.close(id);
        }
    }

    /// Takes away the tabs of files that are not `open`.
    pub(crate) fn keep(&mut self, open: impl Fn(&Path) -> bool) {
        for pane in self.all_mut() {
            pane.files.retain(|file| open(file));
            pane.settle();
        }
    }

    /// Gives an open file a tab in the pane with the focus, unless a pane has one.
    pub(crate) fn add(&mut self, path: &Path) {
        if self.all().iter().any(|pane| pane.has(path)) {
            return;
        }
        if let Some(pane) = self.get_mut(self.focused) {
            pane.files.push(path.to_path_buf());
            pane.settle();
        }
    }

    /// The pane to find a file in: the one with the focus if it has it, or else one that
    /// shows it.
    pub(crate) fn home(&self, path: &Path) -> Option<PaneId> {
        let panes = self.all();
        let has = |pane: &&&Pane| pane.has(path);
        let focused = panes
            .iter()
            .filter(has)
            .find(|pane| pane.id == self.focused);
        let shown = || panes.iter().find(|pane| pane.front() == Some(path));
        focused
            .or_else(shown)
            .or_else(|| panes.iter().find(has))
            .map(|pane| pane.id)
    }

    /// Makes this open file the one in front of the pane with the focus. If only another
    /// pane has it, the focus goes there.
    pub(crate) fn follow(&mut self, path: &Path) {
        if let Some(pane) = self.home(path) {
            self.focused = pane;
        }
        self.show(path);
    }

    /// Changes the paths of the files, for example after they were moved.
    pub(crate) fn rename(&mut self, to: impl Fn(&Path) -> PathBuf) {
        for pane in self.all_mut() {
            for file in pane
                .files
                .iter_mut()
                .chain(&mut pane.previews)
                .chain(&mut pane.front)
            {
                *file = to(file);
            }
        }
    }

    pub(crate) fn areas(&self, area: Rect) -> Areas {
        let mut areas = Areas::default();
        self.root.lay_out(area, &mut areas);
        areas
    }

    /// Moves the line between two panes to the pointer.
    pub(crate) fn drag(&mut self, handle: &Handle, pointer: Pos2) {
        let from = pointer - handle.area.min - egui::Vec2::splat(GAP / 2.0);
        let ratio = match handle.direction {
            Direction::Right => from.x / (handle.area.width() - GAP).max(1.0),
            Direction::Down => from.y / (handle.area.height() - GAP).max(1.0),
        };
        if let Some(split) = self.root.split_mut(handle.split) {
            split.ratio = ratio.clamp(0.0, 1.0);
        }
    }
}

/// The panes as the session file has them. A session with one pane that renders no file has
/// none of it.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Layout {
    root: SavedNode,
    /// Which pane has the focus, counted from the first.
    #[serde(default)]
    focused: usize,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
enum SavedNode {
    Split {
        split: Direction,
        ratio: f32,
        parts: Box<[SavedNode; 2]>,
    },
    Pane {
        tabs: Vec<PathBuf>,
        active: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        previews: Vec<PathBuf>,
    },
}

impl Panes {
    /// The panes to save, without the files that are not to be `kept`; none if that leaves
    /// one pane that only shows texts.
    pub(crate) fn saved(&self, kept: impl Fn(&Path) -> bool) -> Option<Layout> {
        let mut panes = self.clone();
        panes.tools = None;
        panes.keep(kept);
        panes.close_empty();
        let previews = panes.all().iter().any(|pane| !pane.previews.is_empty());
        (panes.is_split() || previews).then(|| Layout {
            focused: panes
                .all()
                .iter()
                .position(|pane| pane.id == panes.focused)
                .unwrap_or(0),
            root: SavedNode::of(&panes.root),
        })
    }

    /// The saved panes, with those of their files that are `open`.
    pub(crate) fn restored(layout: Layout, open: impl Fn(&Path) -> bool) -> Self {
        let mut next = 0;
        let root = layout.root.restored(&mut next);
        let mut panes = Self {
            focused: root.end(true),
            root,
            next,
            tools: None,
        };
        if let Some(id) = panes.all().get(layout.focused).map(|pane| pane.id) {
            panes.focused = id;
        }
        panes.keep(open);
        panes.close_empty();
        panes
    }
}

impl SavedNode {
    fn of(node: &Node) -> Self {
        match node {
            Node::Pane(pane) => Self::Pane {
                tabs: pane.files.clone(),
                active: pane.front.clone(),
                previews: pane.previews.clone(),
            },
            Node::Split(split) => Self::Split {
                split: split.direction,
                ratio: split.ratio,
                parts: Box::new(split.parts.each_ref().map(Self::of)),
            },
        }
    }

    fn restored(self, next: &mut u32) -> Node {
        let mut number = || {
            let id = PaneId(*next);
            *next += 1;
            id
        };
        match self {
            Self::Pane {
                tabs,
                active,
                previews,
            } => Node::Pane(Pane {
                id: number(),
                files: tabs,
                front: active,
                previews,
            }),
            Self::Split {
                split,
                ratio,
                parts,
            } => {
                let id = number();
                Node::Split(Box::new(Split {
                    id,
                    direction: split,
                    ratio: ratio.clamp(0.0, 1.0),
                    parts: parts.map(|part| part.restored(next)),
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panes(files: &[&str]) -> Panes {
        let mut panes = Panes::default();
        for file in files {
            panes.show(Path::new(file));
        }
        panes
    }

    /// The files of each pane, the one in front marked, and the pane with the focus in
    /// brackets.
    fn drawn(panes: &Panes) -> String {
        let pane = |pane: &&Pane| {
            let files: Vec<_> = pane
                .files
                .iter()
                .map(|file| {
                    let front = if pane.front.as_ref() == Some(file) {
                        "*"
                    } else {
                        ""
                    };
                    format!("{}{front}", file.display())
                })
                .collect();
            let files = files.join(" ");
            if pane.id == panes.focused {
                format!("[{files}]")
            } else {
                files
            }
        };
        panes.all().iter().map(pane).collect::<Vec<_>>().join(" | ")
    }

    fn area() -> Rect {
        Rect::from_min_size(Pos2::new(10.0, 20.0), vec2(1005.0, 605.0))
    }

    #[test]
    fn a_split_shows_the_same_file_and_takes_the_focus() {
        let mut panes = panes(&["a", "b"]);
        panes.split(Direction::Right);
        assert_eq!(drawn(&panes), "a b* | [b*]");
        panes.show(Path::new("c"));
        panes.split(Direction::Down);
        assert_eq!(drawn(&panes), "a b* | b c* | [c*]");
        assert_eq!(panes.step(true), PaneId::FIRST);
        panes.focus(PaneId::FIRST);
        panes.split(Direction::Down);
        assert_eq!(drawn(&panes), "a b* | [b*] | b c* | c*");
    }

    #[test]
    fn a_new_pane_comes_on_the_side_it_is_dropped_at() {
        let mut panes = panes(&["a", "b"]);
        panes.split_at(PaneId::FIRST, Side::Left, Some(Path::new("a")));
        assert_eq!(drawn(&panes), "[a*] | a b*");
        panes.split_at(PaneId::FIRST, Side::Up, Some(Path::new("c")));
        assert_eq!(drawn(&panes), "a* | [c*] | a b*");
        let at = |x, y| Side::near(area(), area().lerp_inside(vec2(x, y)));
        assert_eq!(at(0.1, 0.5), Some(Side::Left));
        assert_eq!(at(0.9, 0.2), Some(Side::Right));
        assert_eq!(at(0.5, 0.1), Some(Side::Up));
        assert_eq!(at(0.6, 0.95), Some(Side::Down));
        assert_eq!(at(0.5, 0.5), None);
    }

    #[test]
    fn a_closed_pane_leaves_its_tabs_and_room_to_the_one_beside_it() {
        let mut panes = panes(&["a", "b"]);
        panes.split(Direction::Right);
        panes.show(Path::new("c"));
        panes.split(Direction::Down);
        panes.close(PaneId::FIRST);
        assert_eq!(drawn(&panes), "b c* a | [c*]");
        panes.close(panes.focused());
        assert_eq!(drawn(&panes), "[b c* a]");
        panes.close(panes.focused());
        assert_eq!(drawn(&panes), "[b c* a]", "the only pane stays");
        assert_eq!(panes.areas(area()).panes.len(), 1);
    }

    #[test]
    fn panes_without_files_close() {
        let mut panes = panes(&["a"]);
        panes.split(Direction::Right);
        panes.show(Path::new("b"));
        panes.keep(|file| file == Path::new("a"));
        assert_eq!(drawn(&panes), "a* | [a*]");
        let id = panes.focused();
        panes
            .get_mut(id)
            .expect("the new pane")
            .remove(Path::new("a"), None);
        panes.close_empty();
        assert_eq!(drawn(&panes), "[a*]");
        panes.keep(|_| false);
        panes.close_empty();
        assert_eq!(drawn(&panes), "[]");
    }

    #[test]
    fn a_file_open_in_another_pane_takes_the_focus_there() {
        let mut panes = panes(&["a", "b"]);
        panes.split(Direction::Right);
        panes.follow(Path::new("a"));
        assert_eq!(drawn(&panes), "[a* b] | b*");
        panes.follow(Path::new("b"));
        assert_eq!(drawn(&panes), "[a b*] | b*", "the pane has it already");
    }

    #[test]
    fn panes_fill_the_area_around_the_gaps() {
        let mut panes = panes(&["a"]);
        panes.split(Direction::Right);
        panes.split(Direction::Down);
        let areas = panes.areas(area());
        let rects: Vec<_> = areas.panes.iter().map(|(_, rect)| *rect).collect();
        assert_eq!(
            rects,
            [
                Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(510.0, 625.0)),
                Rect::from_min_max(Pos2::new(515.0, 20.0), Pos2::new(1015.0, 320.0)),
                Rect::from_min_max(Pos2::new(515.0, 325.0), Pos2::new(1015.0, 625.0)),
            ]
        );
    }

    #[test]
    fn a_dragged_line_stops_before_a_pane_is_too_small() {
        let mut panes = panes(&["a"]);
        panes.split(Direction::Right);
        let handle = panes.areas(area()).handles[0];
        panes.drag(&handle, Pos2::new(312.5, 100.0));
        let width = |panes: &Panes| panes.areas(area()).panes[0].1.width();
        assert!((width(&panes) - 300.0).abs() < 1.0);
        panes.drag(&handle, Pos2::new(-50.0, 100.0));
        assert!((width(&panes) - LEAST.x).abs() < 1.0);
        let tiny = Rect::from_min_size(Pos2::ZERO, vec2(40.0, 3.0));
        for (_, rect) in panes.areas(tiny).panes {
            assert!(rect.is_finite() && !rect.is_negative());
        }
    }

    #[test]
    fn a_saved_layout_comes_back_without_the_files_that_are_gone() {
        let mut panes = panes(&["a", "b"]);
        assert!(panes.saved(|_| true).is_none(), "one pane needs no layout");
        panes.split(Direction::Right);
        panes.show(Path::new("c"));
        panes.split(Direction::Down);
        panes.focus(PaneId(1));
        let json = serde_json::to_string(&panes.saved(|_| true)).expect("saves");
        let layout = |json: &str| serde_json::from_str::<Layout>(json).expect("loads");
        let same = Panes::restored(layout(&json), |_| true);
        assert_eq!(drawn(&same), "a b* | [b c*] | c*");
        assert_eq!(
            same.areas(area()).panes.len(),
            panes.areas(area()).panes.len()
        );
        let fewer = Panes::restored(layout(&json), |file| file != Path::new("c"));
        assert_eq!(drawn(&fewer), "a b* | [b*]");
        let none = Panes::restored(layout(&json), |_| false);
        assert_eq!(drawn(&none), "[]");
        assert!(panes.saved(|file| file == Path::new("a")).is_none());
    }
}
