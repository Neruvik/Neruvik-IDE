//! The diff tab: a file's changes inline or side by side, with whitespace modes, the changed
//! words marked inside modified lines, jumping between changes and files, and staging or
//! reverting one hunk from its header.

use crate::git::Diff;
use crate::{Color32, FontId, Path, Stroke, Ui, pal};
use egui::{Align2, Rect, Sense, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub(crate) mod bars;
mod draw;
pub mod model;

pub use model::Whitespace;

/// Rows are this tall, in points.
const ROW: f32 = 20.0;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Inline,
    Split,
}

/// How the diff is drawn: what the person picked, which the project can keep.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Look {
    pub layout: Layout,
    pub whitespace: Whitespace,
    pub show_chars: bool,
    /// Side by side shows every line, rather than folding long runs of unchanged ones.
    pub whole: bool,
}

/// What the person can do with the diff in front of them.
#[derive(Clone, Copy, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent things the open diff allows, each decided by where it came from"
)]
pub struct Caps {
    /// Stage one hunk of a change in the working tree.
    pub stage_hunk: bool,
    /// Take one hunk of a staged change out of the index.
    pub unstage_hunk: bool,
    /// Throw away one hunk of a change in the working tree.
    pub revert_hunk: bool,
    /// Stage the file from the header, or unstage it.
    pub stage_file: Option<bool>,
    pub revert_file: bool,
    /// Where the file is among the changed files: its place and how many there are.
    pub file: Option<(usize, usize)>,
    /// Move single changes, or the selected lines, into the working directory.
    pub move_changes: Option<Move>,
    /// The last move can be taken back.
    pub can_undo: bool,
}

/// Where a change goes when it is moved out of the diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// From a version of a comparison into the working directory, which is on the left when
    /// `work_left`.
    ToWork { work_left: bool },
    /// From a stash into the working directory.
    Apply,
}

/// A line of the diff: its hunk, whether it is an added line, and its number in the text it is
/// in.
pub type Line = (usize, bool, usize);

/// What the diff asks the application to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    StageHunk(usize),
    UnstageHunk(usize),
    RevertHunk(usize),
    StageFile,
    UnstageFile,
    RevertFile,
    OpenFile,
    /// Move a whole hunk into the working directory.
    MoveHunk(usize),
    /// Move these lines, a change or the selected ones, into the working directory.
    MoveLines(Vec<Line>),
    /// The title bar asked to move the selected lines; the diff turns it into `MoveLines`.
    MoveSelected,
    MoveUndo,
    /// A file `1` or `-1` places away in the list of changes.
    File(isize),
    /// Stepping past the first or last change of the file: the neighbouring file's last or
    /// first change.
    Neighbor(isize),
    /// The look changed; `keep` says whether the project remembers it.
    Look {
        keep: Option<bool>,
    },
}

#[derive(Default)]
pub struct State {
    pub look: Look,
    /// The project keeps the look, rather than the user's default.
    pub keep: bool,
    current: usize,
    expanded: HashSet<usize>,
    folded: HashSet<usize>,
    revision: u64,
    jump: Option<usize>,
    /// The next diff opens at its last (`true`) or first change: the person stepped past an edge.
    pub arrive: Option<bool>,
    h_offset: f32,
    /// The lines picked to be moved, and the entry the last pick was at.
    selected: HashSet<Line>,
    anchor: Option<usize>,
    /// The entries on screen in the last frame, to jump only when the target is out of view.
    visible: std::ops::Range<usize>,
    built: Option<Built>,
    /// The two whole texts of the side-by-side view, when the diff has them.
    pub(crate) sides: Option<crate::compare::sides::Sides>,
}

enum Entry {
    File(usize),
    Hunk(usize),
    Line(usize, usize),
    Pair(usize, usize),
    Whitespace(usize),
    Binary,
}

struct Built {
    key: (u64, Whitespace, Layout, u64),
    shown: Vec<model::Shown>,
    pairs: Vec<Vec<(model::Cell, model::Cell)>>,
    entries: Vec<Entry>,
    /// The entry of each hunk's header.
    headers: Vec<usize>,
    /// The entry after the last of each hunk.
    ends: Vec<usize>,
    /// Hunks that change something, in order: what "Change 2 / 3" counts.
    changes: Vec<usize>,
    widest: usize,
}

impl State {
    /// Start at the first change of a diff that was just opened, keeping the one the person was
    /// on when the same file is reopened after a hunk was staged.
    pub fn opened(&mut self, same_file: bool) {
        if let Some(last) = self.arrive.take() {
            self.current = if last { usize::MAX } else { 0 };
            self.h_offset = 0.0;
            self.folded.clear();
        } else if !same_file {
            self.current = 0;
            self.h_offset = 0.0;
            self.folded.clear();
        }
        self.expanded.clear();
        self.selected.clear();
        self.anchor = None;
        self.jump = Some(self.current);
        self.revision += 1;
    }

    /// Jump to the next (`1`) or previous (`-1`) change.
    pub fn step(&mut self, by: isize) {
        if self.two_views()
            && let Some(sides) = &mut self.sides
        {
            sides.step(by);
            return;
        }
        let total = self.built.as_ref().map_or(0, |built| built.changes.len());
        if total == 0 {
            return;
        }
        let next = self.current.saturating_add_signed(by).min(total - 1);
        self.current = next;
        // Only the tint moves when the whole change is already on screen.
        let hunk = self.built.as_ref().map(|built| {
            let hunk = built.changes[next];
            (built.headers[hunk], built.ends[hunk])
        });
        let total_entries = self.built.as_ref().map_or(0, |built| built.entries.len());
        let shown = hunk.is_some_and(|(start, end)| {
            // The end of the list has no partly hidden row after it.
            let at_end = self.visible.end >= total_entries && end <= total_entries;
            self.visible.start < start && (at_end || end < self.visible.end.saturating_sub(1))
        });
        self.jump = (!shown).then_some(next);
    }

    /// Whether the diff is shown as two whole texts rather than as its hunks.
    pub(crate) fn two_views(&self) -> bool {
        self.whole().is_some()
    }

    fn whole(&self) -> Option<&crate::compare::sides::Sides> {
        self.sides
            .as_ref()
            .filter(|_| self.look.layout == Layout::Split)
    }

    pub fn change_count(&self) -> usize {
        if let Some(sides) = self.whole() {
            return sides.change_count();
        }
        self.built.as_ref().map_or(0, |built| built.changes.len())
    }

    pub fn current_change(&self) -> usize {
        self.whole()
            .map_or(self.current, crate::compare::sides::Sides::current_change)
    }

    fn build(&mut self, diff: &Diff) {
        let key = (
            diff.serial,
            self.look.whitespace,
            self.look.layout,
            self.revision,
        );
        if self.built.as_ref().is_some_and(|built| built.key == key) {
            return;
        }
        let mut built = Built {
            key,
            shown: Vec::new(),
            pairs: Vec::new(),
            entries: Vec::new(),
            headers: Vec::new(),
            ends: Vec::new(),
            changes: Vec::new(),
            widest: 0,
        };
        let many = diff.files.len() > 1;
        for (file_index, file) in diff.files.iter().enumerate() {
            if file.binary {
                built.entries.push(Entry::Binary);
            }
            if many && !file.hunks.is_empty() {
                built.entries.push(Entry::File(file_index));
            }
            for hunk in &file.hunks {
                let index = built.shown.len();
                let shown = model::show(hunk, self.look.whitespace);
                built.headers.push(built.entries.len());
                let collapsed = shown.whitespace_only && !self.expanded.contains(&index);
                if !collapsed {
                    built.entries.push(Entry::Hunk(index));
                }
                if !shown.whitespace_only {
                    built.changes.push(index);
                }
                built.widest = built.widest.max(
                    shown
                        .rows
                        .iter()
                        .map(|row| row.text.chars().count())
                        .max()
                        .unwrap_or(0),
                );
                if collapsed {
                    built.entries.push(Entry::Whitespace(index));
                } else if !self.folded.contains(&index) {
                    match self.look.layout {
                        Layout::Inline => built
                            .entries
                            .extend((0..shown.rows.len()).map(|row| Entry::Line(index, row))),
                        Layout::Split => {
                            let pairs = model::sides(&shown.rows);
                            built
                                .entries
                                .extend((0..pairs.len()).map(|pair| Entry::Pair(index, pair)));
                            built.pairs.resize_with(index, Vec::new);
                            built.pairs.push(pairs);
                        }
                    }
                }
                built.ends.push(built.entries.len());
                built.pairs.resize_with(index + 1, Vec::new);
                built.shown.push(shown);
            }
        }
        self.current = self.current.min(built.changes.len().saturating_sub(1));
        if self.jump.is_some() {
            self.jump = Some(self.current);
        }
        self.built = Some(built);
    }

    /// Draw what is above the two texts of the side-by-side view.
    pub(crate) fn bars(&mut self, ui: &mut Ui, diff: &Diff, caps: Caps) -> Vec<Event> {
        let mut events = Vec::new();
        bars::title(ui, diff, caps, 0, &mut events);
        bars::options(ui, self, caps, &mut events);
        bars::side_labels(ui, diff);
        events
    }

    /// Draw the diff tab's content and report what was asked of it.
    pub fn show(&mut self, ui: &mut Ui, diff: &Diff, caps: Caps) -> Vec<Event> {
        self.build(diff);
        let mut events = Vec::new();
        bars::title(ui, diff, caps, self.selected.len(), &mut events);
        bars::options(ui, self, caps, &mut events);
        if self.look.layout == Layout::Split {
            bars::side_labels(ui, diff);
        }
        draw::body(ui, self, diff, caps, &mut events);
        for event in &mut events {
            if *event == Event::MoveSelected {
                let mut lines: Vec<Line> = self.selected.drain().collect();
                lines.sort_unstable();
                *event = Event::MoveLines(lines);
                self.anchor = None;
            }
        }
        events
    }
}

/// The fills of added, removed and changed lines, for the light and the dark palettes.
#[derive(Clone, Copy)]
pub struct Colors {
    pub added: Color32,
    pub removed: Color32,
    pub changed: Color32,
    pub word_added: Color32,
    pub word_removed: Color32,
    pub filler: Color32,
}

impl Colors {
    /// Inline and side-by-side diffs of the Changes tab.
    pub fn changes() -> Self {
        if pal().is_light() {
            Self {
                added: Color32::from_rgb(0xe6, 0xf5, 0xec),
                removed: Color32::from_rgb(0xfc, 0xe8, 0xe8),
                changed: Color32::from_rgb(0xe9, 0xee, 0xf9),
                word_added: Color32::from_rgb(0xb7, 0xe3, 0xc8),
                word_removed: Color32::from_rgb(0xf6, 0xc3, 0xc3),
                filler: Color32::from_rgb(0xf4, 0xf5, 0xf7),
            }
        } else {
            Self {
                added: Color32::from_rgb(0x1c, 0x33, 0x29),
                removed: Color32::from_rgb(0x3f, 0x24, 0x29),
                changed: Color32::from_rgb(0x2a, 0x32, 0x45),
                word_added: Color32::from_rgb(0x2b, 0x5c, 0x44),
                word_removed: Color32::from_rgb(0x6a, 0x32, 0x3b),
                filler: Color32::from_rgb(0x1b, 0x1e, 0x27),
            }
        }
    }

    /// A side-by-side comparison where changes can be moved: lines that have a partner on the
    /// other side are tinted as changed, with their words marked.
    pub fn moves() -> Self {
        if pal().is_light() {
            Self {
                added: Color32::from_rgb(0xe1, 0xf1, 0xe6),
                removed: Color32::from_rgb(0xfb, 0xe3, 0xe3),
                changed: Color32::from_rgb(0xfd, 0xf0, 0xd5),
                word_added: Color32::from_rgb(0xf7, 0xdd, 0xa8),
                word_removed: Color32::from_rgb(0xf7, 0xdd, 0xa8),
                filler: Color32::from_rgb(0xf4, 0xf5, 0xf7),
            }
        } else {
            Self {
                added: Color32::from_rgb(0x1c, 0x33, 0x29),
                removed: Color32::from_rgb(0x3f, 0x24, 0x29),
                changed: Color32::from_rgb(0x3b, 0x33, 0x22),
                word_added: Color32::from_rgb(0x5e, 0x4a, 0x2a),
                word_removed: Color32::from_rgb(0x5e, 0x4a, 0x2a),
                filler: Color32::from_rgb(0x1b, 0x1e, 0x27),
            }
        }
    }

    /// The comparison with another version, which tints changed lines and the gaps opposite them.
    pub fn compare() -> Self {
        if pal().is_light() {
            Self {
                added: Color32::from_rgb(0xc8, 0xe2, 0xd3),
                removed: Color32::from_rgb(0xf3, 0xd6, 0xd6),
                changed: Color32::from_rgb(0xd1, 0xe1, 0xef),
                word_added: Color32::from_rgb(0xf7, 0xdd, 0xa8),
                word_removed: Color32::from_rgb(0xf7, 0xdd, 0xa8),
                filler: Color32::from_rgb(0xf1, 0xf2, 0xf3),
            }
        } else {
            Self {
                added: Color32::from_rgb(0x39, 0x46, 0x47),
                removed: Color32::from_rgb(0x3f, 0x2c, 0x32),
                changed: Color32::from_rgb(0x34, 0x3c, 0x4c),
                word_added: Color32::from_rgb(0x5e, 0x4a, 0x2a),
                word_removed: Color32::from_rgb(0x5e, 0x4a, 0x2a),
                filler: Color32::from_rgb(0x22, 0x25, 0x2e),
            }
        }
    }
}

/// A small button with a border, as the hunk headers and bars use: `true` when clicked.
pub(crate) fn pill(ui: &mut Ui, id: egui::Id, rect: Rect, label: &str, icon: Icon) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let fill = if response.hovered() {
        pal().hover
    } else {
        pal().card
    };
    ui.painter().rect(
        rect,
        6,
        fill,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    let ink = pal().ink;
    let center = pos2(rect.left() + 15.0, rect.center().y);
    icon.paint(ui, center, ink);
    ui.painter().text(
        pos2(rect.left() + 27.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        ink,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response.clicked()
}

/// How wide a pill with `label` needs to be.
pub(crate) fn pill_width(ui: &Ui, label: &str) -> f32 {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), pal().ink);
    galley.size().x + 27.0 + 11.0
}

#[derive(Clone, Copy)]
pub(crate) enum Icon {
    Plus,
    Minus,
    Undo,
    Open,
    /// An arrow to the left against a bar: the change goes into the working directory.
    Pull,
    /// A bent arrow: apply.
    Enter,
    /// An arrow to the right against a bar: the left side's file goes into the result.
    PullRight,
    Check,
    Trash,
}

impl Icon {
    pub(crate) fn paint(self, ui: &Ui, at: egui::Pos2, color: Color32) {
        let stroke = Stroke::new(1.4_f32, color);
        let painter = ui.painter();
        match self {
            Self::Plus => {
                painter.line_segment([at + vec2(-4.0, 0.0), at + vec2(4.0, 0.0)], stroke);
                painter.line_segment([at + vec2(0.0, -4.0), at + vec2(0.0, 4.0)], stroke);
            }
            Self::Minus => {
                painter.line_segment([at + vec2(-4.0, 0.0), at + vec2(4.0, 0.0)], stroke);
            }
            Self::Open => {
                painter.rect_stroke(
                    Rect::from_center_size(at + vec2(-1.0, 1.0), vec2(9.0, 9.0)),
                    2,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                painter.line_segment([at + vec2(0.0, 0.0), at + vec2(5.0, -5.0)], stroke);
                painter.line_segment([at + vec2(1.5, -5.0), at + vec2(5.0, -5.0)], stroke);
                painter.line_segment([at + vec2(5.0, -5.0), at + vec2(5.0, -1.5)], stroke);
            }
            Self::Pull => pull_arrow(painter, at, stroke),
            Self::PullRight => {
                painter.line_segment([at + vec2(5.0, -4.5), at + vec2(5.0, 4.5)], stroke);
                painter.line_segment([at + vec2(-5.0, 0.0), at + vec2(4.0, 0.0)], stroke);
                painter.line_segment([at + vec2(4.0, 0.0), at + vec2(0.5, -3.5)], stroke);
                painter.line_segment([at + vec2(4.0, 0.0), at + vec2(0.5, 3.5)], stroke);
            }
            Self::Check => {
                painter.add(egui::Shape::line(
                    vec![
                        at + vec2(-4.5, 0.5),
                        at + vec2(-1.5, 3.5),
                        at + vec2(4.5, -3.5),
                    ],
                    stroke,
                ));
            }
            Self::Trash => {
                painter.line_segment([at + vec2(-5.0, -3.5), at + vec2(5.0, -3.5)], stroke);
                painter.line_segment([at + vec2(-1.5, -5.0), at + vec2(1.5, -5.0)], stroke);
                painter.rect_stroke(
                    Rect::from_min_max(at + vec2(-3.5, -3.5), at + vec2(3.5, 5.0)),
                    1,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
            Self::Enter => enter_arrow(painter, at, stroke),
            Self::Undo => {
                painter.add(egui::Shape::line(
                    vec![
                        at + vec2(-4.0, -1.5),
                        at + vec2(0.0, -4.5),
                        at + vec2(4.0, -2.0),
                        at + vec2(4.5, 2.0),
                        at + vec2(1.5, 4.0),
                        at + vec2(-2.0, 3.5),
                    ],
                    stroke,
                ));
                painter.add(egui::Shape::line(
                    vec![
                        at + vec2(-4.0, -5.0),
                        at + vec2(-4.0, -1.5),
                        at + vec2(-0.5, -1.5),
                    ],
                    stroke,
                ));
            }
        }
    }
}

/// The label of a whitespace mode in the toolbar button.
pub fn mode_label(mode: Whitespace) -> String {
    match mode {
        Whitespace::Keep => t!("diff.ws.show"),
        Whitespace::EndOfLine => t!("diff.ws.short_eol"),
        Whitespace::Amount => t!("diff.ws.short_amount"),
        Whitespace::All => t!("diff.ws.short_all"),
        Whitespace::BlankLines => t!("diff.ws.short_blank"),
    }
    .into_owned()
}

/// A muted breadcrumb: the directory and the file name.
pub(crate) fn crumbs(path: &Path) -> (String, String) {
    let name = path
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map_or_default(|dir| format!("{}/", dir.display()));
    (dir, name)
}

/// An arrow pointing left that ends at a bar.
pub(crate) fn pull_arrow(painter: &egui::Painter, at: egui::Pos2, stroke: Stroke) {
    painter.line_segment([at + vec2(-5.0, -4.5), at + vec2(-5.0, 4.5)], stroke);
    painter.line_segment([at + vec2(-4.0, 0.0), at + vec2(5.0, 0.0)], stroke);
    painter.line_segment([at + vec2(-4.0, 0.0), at + vec2(-0.5, -3.5)], stroke);
    painter.line_segment([at + vec2(-4.0, 0.0), at + vec2(-0.5, 3.5)], stroke);
}

/// A bent arrow: down, then left.
pub(crate) fn enter_arrow(painter: &egui::Painter, at: egui::Pos2, stroke: Stroke) {
    painter.add(egui::Shape::line(
        vec![
            at + vec2(5.0, -4.5),
            at + vec2(5.0, 1.0),
            at + vec2(-4.5, 1.0),
        ],
        stroke,
    ));
    painter.line_segment([at + vec2(-4.5, 1.0), at + vec2(-1.5, -2.0)], stroke);
    painter.line_segment([at + vec2(-4.5, 1.0), at + vec2(-1.5, 4.0)], stroke);
}

/// A double arrow, `»` or `«`.
pub(crate) fn double_chevron(painter: &egui::Painter, at: egui::Pos2, right: bool, stroke: Stroke) {
    let sign = if right { 1.0 } else { -1.0 };
    for shift in [-2.5_f32, 2.5] {
        let x = at.x + shift;
        painter.add(egui::Shape::line(
            vec![
                pos2(x - 2.0 * sign, at.y - 3.5),
                pos2(x + 1.0 * sign, at.y),
                pos2(x - 2.0 * sign, at.y + 3.5),
            ],
            stroke,
        ));
    }
}
