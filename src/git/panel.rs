//! The Git side panel: the Changes, Stash and Compare tabs, the file lists in flat or tree view
//! and the commit box.

use super::{
    Action, App, Change, Color32, Context, FontId, Key, Path, PathBuf, Place, RichText, Side,
    Status, Stroke, Ui, chrome, export, mark_color, mpsc, name, pal, stash,
};
use crate::caption;
use std::collections::{BTreeMap, HashSet};

mod compare;
mod conflicts;
use std::sync::Arc;

/// Room the commit box takes under the file list.
const COMMIT_HEIGHT: f32 = 156.0;
const ROW: f32 = 26.0;
const INDENT: f32 = 14.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Changes,
    Stash,
    Compare,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Staged,
    Changed,
    Untracked,
}

impl Section {
    fn key(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Changed => "changed",
            Self::Untracked => "untracked",
        }
    }

    fn title(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Staged => t!("git.section.staged"),
            Self::Changed => t!("git.section.changed"),
            Self::Untracked => t!("git.section.untracked"),
        }
    }

    fn action(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Staged => t!("git.unstage_all"),
            Self::Changed | Self::Untracked => t!("git.stage_all"),
        }
    }
}

/// A row of the directory tree.
#[derive(Debug, PartialEq)]
pub enum Entry {
    Dir {
        key: String,
        label: String,
        depth: usize,
        files: Vec<Change>,
        expanded: bool,
    },
    File {
        change: Change,
        depth: usize,
    },
}

#[derive(Default)]
struct Node {
    dirs: BTreeMap<String, Node>,
    files: Vec<Change>,
}

impl Node {
    fn insert(&mut self, components: &[String], change: &Change) {
        match components {
            [] => self.files.push(change.clone()),
            [first, rest @ ..] => self
                .dirs
                .entry(first.clone())
                .or_default()
                .insert(rest, change),
        }
    }

    fn collect(&self, into: &mut Vec<Change>) {
        for dir in self.dirs.values() {
            dir.collect(into);
        }
        into.extend(self.files.iter().cloned());
    }
}

/// Arrange changes as a directory tree: directories first, a chain of directories with a single
/// child shown as one row, and the children of a folded directory left out. `scope` keeps the
/// folded state of one list apart from another.
pub fn tree_rows(changes: &[Change], scope: &str, collapsed: &HashSet<String>) -> Vec<Entry> {
    let mut root = Node::default();
    for change in changes {
        let mut components: Vec<String> = change
            .path
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        components.pop();
        root.insert(&components, change);
    }
    let mut out = Vec::new();
    walk(&root, "", 0, scope, collapsed, &mut out);
    out
}

fn walk(
    node: &Node,
    prefix: &str,
    depth: usize,
    scope: &str,
    collapsed: &HashSet<String>,
    out: &mut Vec<Entry>,
) {
    for (dir, child) in &node.dirs {
        let mut label = dir.clone();
        let mut path = join(prefix, dir);
        let mut current = child;
        while current.files.is_empty() && current.dirs.len() == 1 {
            let (next, node) = current.dirs.iter().next().expect("one child directory");
            label = format!("{label}/{next}");
            path = join(&path, next);
            current = node;
        }
        let key = format!("{scope}:{path}");
        let expanded = !collapsed.contains(&key);
        let mut files = Vec::new();
        current.collect(&mut files);
        out.push(Entry::Dir {
            key,
            label,
            depth,
            files,
            expanded,
        });
        if expanded {
            walk(current, &path, depth + 1, scope, collapsed, out);
        }
    }
    let mut files: Vec<_> = node.files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    for change in files {
        out.push(Entry::File {
            change: change.clone(),
            depth,
        });
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

/// The keys of every directory in the tree, to fold or open them all.
fn directory_keys(changes: &[Change], scope: &str) -> Vec<String> {
    tree_rows(changes, scope, &HashSet::new())
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Dir { key, .. } => Some(key),
            Entry::File { .. } => None,
        })
        .collect()
}

/// The changes whose path contains `filter`, ignoring case.
fn filtered(changes: &[Change], filter: &str) -> Vec<Change> {
    let filter = filter.trim().to_lowercase();
    changes
        .iter()
        .filter(|change| {
            filter.is_empty()
                || change
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&filter)
        })
        .cloned()
        .collect()
}

/// What a click in a file list asks for.
enum Click {
    Open(Change, Place),
    /// The changes to stage, or to unstage when the flag is set.
    Toggle(Vec<Change>, bool),
    Fold(String),
    Discard(Change),
    /// Add the file to the selection, or take it out, with Ctrl or Cmd and a click.
    Pick(PathBuf),
}

/// How a file list is drawn.
struct Look<'a> {
    tree: bool,
    scope: &'a str,
    /// The file whose diff is open.
    selected: Option<&'a Path>,
    /// Files picked for an export.
    picked: Option<&'a HashSet<PathBuf>>,
    /// `Some(staged)` gives every row a checkbox that stages or unstages it.
    checks: Option<bool>,
    can_discard: bool,
    busy: bool,
    /// Lines added and removed per file, shown at the end of each row.
    stats: Option<&'a std::collections::HashMap<PathBuf, (usize, usize)>>,
}

pub(in crate::git) fn clipped(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(8.0));
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

pub(in crate::git) fn paint_text(
    ui: &Ui,
    galley: Arc<egui::Galley>,
    left: f32,
    center_y: f32,
) -> f32 {
    let width = galley.size().x;
    let top = center_y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(left, top), galley, pal().ink);
    left + width
}

pub(in crate::git) fn paint_chevron(ui: &Ui, center: egui::Pos2, open: bool, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let points = if open {
        [
            center + egui::vec2(-3.5, -1.8),
            center + egui::vec2(0.0, 1.8),
            center + egui::vec2(3.5, -1.8),
        ]
    } else {
        [
            center + egui::vec2(-1.8, -3.5),
            center + egui::vec2(1.8, 0.0),
            center + egui::vec2(-1.8, 3.5),
        ]
    };
    ui.painter().line(points.to_vec(), stroke);
}

fn paint_checkbox(ui: &Ui, center: egui::Pos2, checked: bool, hovered: bool) {
    let rect = egui::Rect::from_center_size(center, egui::vec2(14.0, 14.0));
    if checked {
        ui.painter().rect_filled(rect, 4.0, pal().accent);
        let stroke = Stroke::new(1.6_f32, pal().on_accent);
        ui.painter().line(
            vec![
                center + egui::vec2(-3.5, 0.2),
                center + egui::vec2(-1.0, 3.0),
                center + egui::vec2(3.6, -2.8),
            ],
            stroke,
        );
    } else {
        let line = if hovered { pal().accent } else { pal().muted };
        ui.painter().rect(
            rect,
            4.0,
            pal().base,
            Stroke::new(1.0_f32, line),
            egui::StrokeKind::Inside,
        );
    }
}

fn paint_badge(ui: &Ui, center: egui::Pos2, mark: char) {
    let rect = egui::Rect::from_center_size(center, egui::vec2(17.0, 17.0));
    let color = if mark == 'U' {
        pal().muted
    } else {
        mark_color(mark)
    };
    ui.painter().rect(
        rect,
        4.0,
        color.gamma_multiply(0.18),
        Stroke::new(1.0_f32, color.gamma_multiply(0.7)),
        egui::StrokeKind::Inside,
    );
    let shown = if mark == 'U' { '?' } else { mark };
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        shown,
        FontId::monospace(10.5),
        color,
    );
}

fn paint_folder(ui: &Ui, center: egui::Pos2) {
    let color = pal().muted;
    let body = egui::Rect::from_center_size(center + egui::vec2(0.0, 1.0), egui::vec2(14.0, 10.0));
    ui.painter().rect_stroke(
        body,
        2.0,
        Stroke::new(1.2_f32, color),
        egui::StrokeKind::Inside,
    );
    ui.painter().line_segment(
        [
            egui::pos2(body.left() + 1.0, body.top() - 1.5),
            egui::pos2(body.left() + 5.0, body.top() - 1.5),
        ],
        Stroke::new(1.6_f32, color),
    );
}

/// One row of a file list. Returns the row and, when it has one, its checkbox.
fn row_frame(ui: &mut Ui, selected: bool) -> (egui::Rect, egui::Response) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 6.0, pal().active);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal().card);
    }
    (rect, response)
}

fn check_target(
    ui: &mut Ui,
    rect: egui::Rect,
    center: egui::Pos2,
    id: egui::Id,
    checked: bool,
    label: &str,
    busy: bool,
) -> egui::Response {
    let area = egui::Rect::from_center_size(center, egui::vec2(20.0, ROW - 2.0)).intersect(rect);
    let toggle = ui.interact(area, id, egui::Sense::click());
    toggle.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, !busy, checked, label));
    paint_checkbox(ui, center, checked, toggle.hovered() && !busy);
    toggle
}

/// `+added −removed`, right-aligned to `right`; returns where the text starts.
fn paint_stat(ui: &Ui, right: f32, center_y: f32, added: usize, removed: usize) -> f32 {
    let minus = clipped(
        ui,
        &format!("−{removed}"),
        FontId::monospace(11.0),
        pal().error,
        60.0,
    );
    let plus = clipped(
        ui,
        &format!("+{added}"),
        FontId::monospace(11.0),
        pal().green,
        60.0,
    );
    let left_minus = right - minus.size().x;
    paint_text(ui, minus, left_minus, center_y);
    let left_plus = left_minus - 8.0 - plus.size().x;
    paint_text(ui, plus, left_plus, center_y);
    left_plus
}

/// A file row; returns the click it asks for.
fn file_row(
    ui: &mut Ui,
    look: &Look<'_>,
    change: &Change,
    depth: usize,
    flat: bool,
) -> Option<Click> {
    let selected = look.selected == Some(change.path.as_path())
        || look
            .picked
            .is_some_and(|picked| picked.contains(&change.path));
    let (rect, row) = row_frame(ui, selected);
    let file_name = name(&change.path);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &file_name));
    let mut click = None;
    let mut x = rect.left() + 6.0 + depth as f32 * INDENT;
    if !flat {
        x += INDENT;
    }
    let center_y = rect.center().y;
    let mut toggled = false;
    if let Some(staged) = look.checks {
        let label = format!(
            "{} · {file_name}",
            if staged {
                t!("git.change.unstage")
            } else {
                t!("git.change.stage")
            }
        );
        let id = ui
            .scope_id()
            .with(("git-check", look.scope, &change.path, staged));
        let toggle = check_target(
            ui,
            rect,
            egui::pos2(x + 8.0, center_y),
            id,
            staged,
            &label,
            look.busy,
        );
        toggled = toggle.clicked() && !look.busy;
        if toggled {
            click = Some(Click::Toggle(vec![change.clone()], staged));
        }
        x += 22.0;
    }
    paint_badge(ui, egui::pos2(x + 8.5, center_y), change.mark);
    x += 24.0;
    let mut right = rect.right() - 6.0;
    if let Some((added, removed)) = look.stats.and_then(|stats| stats.get(&change.path)) {
        right = paint_stat(ui, right, center_y, *added, *removed);
    }
    let room = right - x - 4.0;
    let ink = if selected {
        pal().active_ink
    } else {
        pal().ink
    };
    let text = clipped(ui, &file_name, FontId::proportional(13.0), ink, room);
    let end = paint_text(ui, text, x, center_y);
    if flat {
        let parent = change.path.parent().filter(|p| !p.as_os_str().is_empty());
        if let Some(parent) = parent {
            let left = right - end - 6.0 - 14.0;
            if left > 24.0 {
                let galley = clipped(
                    ui,
                    &parent.display().to_string(),
                    FontId::proportional(11.5),
                    pal().muted,
                    right - end - 14.0,
                );
                paint_text(ui, galley, end + 8.0, center_y);
            }
        }
    }
    let row = row.on_hover_text(change.path.display().to_string());
    if row.clicked() && !toggled && ui.input(|input| input.modifiers.command) {
        click = Some(Click::Pick(change.path.clone()));
    } else if row.clicked() && !toggled {
        let place = if look.checks == Some(true) {
            Place::Staged
        } else {
            Place::Work
        };
        click = Some(Click::Open(change.clone(), place));
    }
    if look.can_discard && !matches!(change.mark, 'U' | '!') {
        row.context_menu(|ui| {
            if ui.button(t!("git.discard.menu")).clicked() {
                click = Some(Click::Discard(change.clone()));
                ui.close();
            }
        });
    }
    click
}

fn dir_row(
    ui: &mut Ui,
    look: &Look<'_>,
    key: &str,
    label: &str,
    depth: usize,
    files: &[Change],
    expanded: bool,
) -> Option<Click> {
    let (rect, row) = row_frame(ui, false);
    row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, expanded, label));
    let mut click = None;
    let _ = look;
    let mut x = rect.left() + 6.0 + depth as f32 * INDENT;
    let center_y = rect.center().y;
    paint_chevron(ui, egui::pos2(x + 5.0, center_y), expanded, pal().muted);
    x += INDENT;
    paint_folder(ui, egui::pos2(x + 8.0, center_y));
    x += 24.0;
    let count = files.len().to_string();
    let count_galley = clipped(ui, &count, FontId::proportional(11.5), pal().muted, 40.0);
    let count_width = count_galley.size().x;
    let room = rect.right() - x - count_width - 14.0;
    let text = clipped(ui, label, FontId::proportional(13.0), pal().ink, room);
    paint_text(ui, text, x, center_y);
    paint_text(ui, count_galley, rect.right() - count_width - 8.0, center_y);
    if row.clicked() {
        click = Some(Click::Fold(key.to_owned()));
    }
    click
}

/// A list of files, flat or as a tree; returns the last click.
fn file_list(
    ui: &mut Ui,
    changes: &[Change],
    look: &Look<'_>,
    collapsed: &HashSet<String>,
) -> Option<Click> {
    let mut click = None;
    if look.tree {
        for entry in tree_rows(changes, look.scope, collapsed) {
            let result = match &entry {
                Entry::Dir {
                    key,
                    label,
                    depth,
                    files,
                    expanded,
                } => dir_row(ui, look, key, label, *depth, files, *expanded),
                Entry::File { change, depth } => file_row(ui, look, change, *depth, false),
            };
            click = result.or(click);
        }
    } else {
        for change in changes {
            click = file_row(ui, look, change, 0, true).or(click);
        }
    }
    click
}

/// The header of a section of the Changes tab: fold arrow, title, count, and its bulk action.
fn section_header(
    ui: &mut Ui,
    section: Section,
    count: usize,
    folded: bool,
    busy: bool,
) -> (bool, bool) {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW + 2.0),
        egui::Sense::click(),
    );
    let title = section.title();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, !folded, &title));
    let center_y = rect.center().y;
    ui.painter().rect_filled(rect, 0.0, pal().chrome);
    paint_chevron(
        ui,
        egui::pos2(rect.left() + 10.0, center_y),
        !folded,
        pal().muted,
    );
    let galley = clipped(
        ui,
        &title,
        FontId::proportional(11.0),
        pal().muted,
        rect.width(),
    );
    let after = paint_text(ui, galley, rect.left() + 22.0, center_y);
    let pill = clipped(
        ui,
        &count.to_string(),
        FontId::proportional(10.5),
        pal().ink,
        30.0,
    );
    let pill_rect = egui::Rect::from_min_size(
        egui::pos2(after + 7.0, center_y - 8.0),
        egui::vec2(pill.size().x + 10.0, 16.0),
    );
    ui.painter().rect_filled(pill_rect, 8.0, pal().soft_line);
    paint_text(ui, pill, pill_rect.left() + 5.0, center_y);
    let label = section.action();
    let action_galley = clipped(ui, &label, FontId::proportional(11.5), pal().accent, 120.0);
    let width = action_galley.size().x;
    let action_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - width - 12.0, rect.top()),
        rect.max,
    );
    let action = ui.interact(
        action_rect,
        ui.scope_id().with(("git-section-action", section.key())),
        egui::Sense::click(),
    );
    action.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            !busy,
            format!("{label} · {title}").as_str(),
        )
    });
    let color = if action.hovered() && !busy {
        pal().ink
    } else {
        pal().accent
    };
    let action_galley = clipped(ui, &label, FontId::proportional(11.5), color, 120.0);
    paint_text(ui, action_galley, rect.right() - width - 6.0, center_y);
    (
        response.clicked() && !action.clicked(),
        action.clicked() && !busy,
    )
}

#[derive(Clone, Copy)]
enum Glyph {
    List,
    Tree,
    Filter,
    Refresh,
    Expand,
    Collapse,
    Copy,
    Share,
}

fn paint_glyph(ui: &Ui, glyph: Glyph, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.3_f32, color);
    let at = |x: f32, y: f32| center + egui::vec2(x, y);
    let line = |from: egui::Pos2, to: egui::Pos2| ui.painter().line_segment([from, to], stroke);
    match glyph {
        Glyph::Copy => {
            let back = egui::Rect::from_center_size(at(-1.5, -1.5), egui::vec2(8.0, 9.0));
            let front = egui::Rect::from_center_size(at(1.5, 1.5), egui::vec2(8.0, 9.0));
            ui.painter()
                .rect_stroke(back, 1.5, stroke, egui::StrokeKind::Inside);
            ui.painter()
                .rect(front, 1.5, pal().side, stroke, egui::StrokeKind::Inside);
        }
        Glyph::Share => {
            line(at(0.0, -5.5), at(0.0, 2.0));
            ui.painter()
                .line(vec![at(-3.0, -2.5), at(0.0, -5.5), at(3.0, -2.5)], stroke);
            ui.painter().line(
                vec![at(-5.0, 0.0), at(-5.0, 5.5), at(5.0, 5.5), at(5.0, 0.0)],
                stroke,
            );
        }
        Glyph::List => {
            for y in [-4.5, 0.0, 4.5] {
                line(at(-5.0, y), at(5.5, y));
            }
        }
        Glyph::Tree => {
            line(at(-5.5, -4.5), at(-1.0, -4.5));
            line(at(-3.0, -4.5), at(-3.0, 4.5));
            line(at(-3.0, 0.0), at(1.0, 0.0));
            line(at(-3.0, 4.5), at(1.0, 4.5));
            line(at(2.5, 0.0), at(5.5, 0.0));
            line(at(2.5, 4.5), at(5.5, 4.5));
        }
        Glyph::Filter => {
            ui.painter().line(
                vec![at(-5.5, -4.5), at(5.5, -4.5), at(1.0, 0.5), at(1.0, 5.0)],
                stroke,
            );
            line(at(-1.0, 5.0), at(1.0, 5.0));
            line(at(-1.0, 5.0), at(-1.0, 0.5));
            line(at(-1.0, 0.5), at(-5.5, -4.5));
        }
        Glyph::Refresh => {
            let radius = 5.2;
            let points: Vec<_> = (0..=14)
                .map(|step| {
                    let angle = -0.4 + step as f32 / 14.0 * 4.9;
                    at(radius * angle.cos(), radius * angle.sin())
                })
                .collect();
            ui.painter().line(points, stroke);
            let tip = at(radius * (-0.4_f32).cos(), radius * (-0.4_f32).sin());
            line(tip, tip + egui::vec2(-3.2, -0.4));
            line(tip, tip + egui::vec2(0.4, 3.2));
        }
        Glyph::Expand => {
            ui.painter()
                .line(vec![at(-4.0, -5.0), at(0.0, -1.5), at(4.0, -5.0)], stroke);
            ui.painter()
                .line(vec![at(-4.0, 1.5), at(0.0, 5.0), at(4.0, 1.5)], stroke);
        }
        Glyph::Collapse => {
            ui.painter()
                .line(vec![at(-4.0, -1.5), at(0.0, -5.0), at(4.0, -1.5)], stroke);
            ui.painter()
                .line(vec![at(-4.0, 5.0), at(0.0, 1.5), at(4.0, 5.0)], stroke);
        }
    }
}

fn glyph_button(ui: &mut Ui, glyph: Glyph, active: bool, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    if active {
        ui.painter().rect(
            rect,
            6.0,
            pal().active,
            Stroke::new(1.0_f32, pal().accent_line),
            egui::StrokeKind::Inside,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal().hover);
    }
    let color = if active { pal().accent } else { pal().muted };
    paint_glyph(ui, glyph, rect.center(), color);
    response.on_hover_text(label)
}

/// Draw the tabs; returns the one clicked.
fn tab_bar(ui: &mut Ui, current: Tab, counts: [usize; 3]) -> Option<Tab> {
    let mut picked = None;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0_f32, pal().line),
    );
    let mut x = rect.left();
    for (tab, title, count) in [
        (Tab::Changes, t!("git.tab.changes"), counts[0]),
        (Tab::Stash, t!("git.tab.stash"), counts[1]),
        (Tab::Compare, t!("git.tab.compare"), counts[2]),
    ] {
        let selected = tab == current;
        let color = if selected { pal().accent } else { pal().muted };
        let font = FontId::proportional(13.0);
        let galley = clipped(ui, &title, font, color, 120.0);
        let badge = (count > 0).then(|| {
            clipped(
                ui,
                &count.to_string(),
                FontId::proportional(11.0),
                pal().muted,
                40.0,
            )
        });
        let width = galley.size().x + badge.as_ref().map_or(0.0, |b| b.size().x + 5.0) + 12.0;
        let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(width, 30.0));
        let response = ui.interact(
            cell,
            ui.scope_id().with(("git-tab", title.as_ref())),
            egui::Sense::click(),
        );
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, &title));
        if response.hovered() && !selected {
            ui.painter()
                .rect_filled(cell.shrink2(egui::vec2(0.0, 3.0)), 6.0, pal().card);
        }
        let center_y = cell.center().y - 1.0;
        let end = paint_text(ui, galley, cell.left() + 6.0, center_y);
        if let Some(badge) = badge {
            paint_text(ui, badge, end + 5.0, center_y + 1.0);
        }
        if selected {
            ui.painter().line_segment(
                [
                    egui::pos2(cell.left() + 4.0, rect.bottom() - 1.0),
                    egui::pos2(cell.right() - 4.0, rect.bottom() - 1.0),
                ],
                Stroke::new(2.0_f32, pal().accent),
            );
        }
        if response.clicked() {
            picked = Some(tab);
        }
        x += width + 2.0;
    }
    picked
}

/// What the branch menu asks for besides switching.
enum BranchPick {
    /// Compare a branch with the working directory.
    Compare(String),
    /// Open the Branches tab of the bottom panel.
    Manage,
}

/// The current branch, with a menu to switch it, and push and pull with how far it is from its
/// upstream.
fn branch_row(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    status: &Status,
    branches: &[String],
    busy: bool,
    compare: &mut Option<BranchPick>,
    strategy: &mut super::PullStrategy,
) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let push_hint = match &status.upstream {
                Some(upstream) => t!("git.push.hint", upstream = upstream).into_owned(),
                None => t!("git.push.hint_first").into_owned(),
            };
            if ui
                .add_enabled(
                    !busy && status.branch.is_some(),
                    egui::Button::new(RichText::new(format!("↑ {}", status.ahead)).size(11.5)),
                )
                .on_hover_text(t!("git.push.tooltip", hint = push_hint))
                .clicked()
            {
                action = Some(Action::OpenPush);
            }
            let pull = ui
                .add_enabled(
                    !busy && status.upstream.is_some(),
                    egui::Button::new(RichText::new(format!("↓ {}", status.behind)).size(11.5)),
                )
                .on_hover_text(t!(
                    "git.pull.tooltip",
                    flags = strategy.flags().join(" "),
                    strategy = strategy.label()
                ))
                .on_disabled_hover_text(t!("git.pull.disabled"));
            if pull.clicked() {
                action = Some(Action::Pull {
                    strategy: *strategy,
                    from: None,
                });
            }
            pull.context_menu(|ui| {
                ui.label(RichText::new(t!("git.pull.strategy")).size(11.5).weak());
                for choice in super::PullStrategy::ALL {
                    if ui
                        .selectable_label(*strategy == choice, choice.label())
                        .clicked()
                    {
                        *strategy = choice;
                        ui.close();
                    }
                }
            });
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let detached = t!("git.detached_head");
                let current = status.branch.as_deref().unwrap_or(&detached);
                chrome::paint_small_icon(ui, atlas, 2);
                egui::ComboBox::from_id_salt("git-branch")
                    .selected_text(RichText::new(current).monospace().size(12.0))
                    .width(ui.available_width().max(60.0))
                    .truncate()
                    .show_ui(ui, |ui| {
                        for branch in branches {
                            let here = status.branch.as_deref() == Some(branch.as_str());
                            ui.horizontal(|ui| {
                                if ui.selectable_label(here, branch).clicked() && !here && !busy {
                                    action = Some(Action::Checkout(branch.clone()));
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .small_button("vs")
                                            .on_hover_text(t!(
                                                "git.compare.branch",
                                                branch = branch.as_str()
                                            ))
                                            .clicked()
                                        {
                                            *compare = Some(BranchPick::Compare(branch.clone()));
                                            ui.close();
                                        }
                                    },
                                );
                            });
                        }
                        ui.separator();
                        if ui.button(t!("git.branches.manage")).clicked() {
                            *compare = Some(BranchPick::Manage);
                            ui.close();
                        }
                    })
                    .response
                    .on_hover_text(t!("git.branch.switch"));
            });
        });
    });
    action
}

fn no_repository(ui: &mut Ui, error: Option<&str>) {
    ui.label(RichText::new(t!("git.no_repository")).color(pal().muted));
    if let Some(error) = error {
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(error)
                    .monospace()
                    .size(11.0)
                    .color(pal().error),
            )
            .selectable(true)
            .wrap(),
        );
    }
}

impl App {
    pub(crate) fn git_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut refresh = false;
        self.sidebar_header_with(
            ui,
            crate::Sidebar::Git,
            "Git",
            |ui| {
                refresh = glyph_button(ui, Glyph::Refresh, false, &t!("git.refresh")).clicked();
            },
            |_| {},
        );
        if refresh {
            self.git.wanted = true;
        }
        if self.workspace.is_none() {
            ui.label(t!("git.open_project"));
            return;
        }
        let Some(status) = self.git.status.take() else {
            if self.git.loaded {
                no_repository(ui, self.git.error.as_deref());
            } else {
                ui.spinner();
            }
            return;
        };
        let action = self.git_content(ui, ctx, &status);
        self.git.status = Some(status);
        let action = self.abort_window(ctx).or(action);
        if let Some(error) = &self.git.error {
            ui.add(
                egui::Label::new(RichText::new(error).color(pal().error).size(12.0))
                    .selectable(true)
                    .wrap(),
            );
        }
        if let Some(action) = action {
            self.git.error = None;
            self.guarded_git(action, ctx);
        }
    }

    fn git_content(&mut self, ui: &mut Ui, ctx: &Context, status: &Status) -> Option<Action> {
        let busy = self.git.busy();
        if status.operation.is_some() || !status.conflicts.is_empty() {
            return self.conflicts_panel(ui, ctx, status, busy);
        }
        let mut compare = None;
        let strategy = self.preferences.git_pull;
        let mut action = branch_row(
            ui,
            self.icon_atlas.as_ref(),
            status,
            &self.git.branches,
            busy,
            &mut compare,
            &mut self.preferences.git_pull,
        );
        if self.preferences.git_pull != strategy {
            self.save_preferences();
        }
        match compare {
            Some(BranchPick::Compare(branch)) => {
                self.compare_sides(stash::Rev::Ref(branch), stash::Rev::Work);
            }
            Some(BranchPick::Manage) => {
                self.panels.show(crate::Dock::Branches);
                self.git.wanted = true;
            }
            None => {}
        }
        ui.add_space(4.0);
        let counts = [status.count(), self.git.stashes.len(), 0];
        if let Some(tab) = tab_bar(ui, self.git.tab, counts) {
            self.git.tab = tab;
        }
        ui.add_space(4.0);
        let picked = match self.git.tab {
            Tab::Changes => self.changes_tab(ui, ctx, status, busy),
            Tab::Stash => self.stash_tab(ui, ctx, status, busy),
            Tab::Compare => self.compare_tab(ui, ctx, status, busy),
        };
        action = picked.or(action);
        if busy {
            ui.spinner();
        }
        action
    }

    /// The flat or tree toggle, expand and collapse, and the filter; shared by every tab.
    fn list_toolbar(
        &mut self,
        ui: &mut Ui,
        directories: &[String],
        summary: Option<&(String, (usize, usize))>,
        export: Option<&Status>,
    ) -> Option<export::Request> {
        let tree = self.preferences.git_tree;
        let mut request = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let list = glyph_button(ui, Glyph::List, !tree, &t!("git.view.list")).clicked();
            let dirs = glyph_button(ui, Glyph::Tree, tree, &t!("git.view.tree")).clicked();
            if (list && tree) || (dirs && !tree) {
                self.preferences.git_tree = !tree;
                self.save_preferences();
            }
            if let Some((text, (added, removed))) = summary {
                ui.add_space(4.0);
                ui.label(RichText::new(text).size(12.0).color(pal().muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("−{removed}"))
                            .monospace()
                            .size(11.5)
                            .color(pal().error),
                    );
                    ui.label(
                        RichText::new(format!("+{added}"))
                            .monospace()
                            .size(11.5)
                            .color(pal().green),
                    );
                });
                return;
            }
            let label = if tree {
                t!("git.view.tree.label")
            } else {
                t!("git.view.list.label")
            };
            ui.label(RichText::new(label).size(12.0).color(pal().muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(status) = export {
                    let button = glyph_button(ui, Glyph::Share, false, &t!("git.export.tooltip"));
                    egui::Popup::menu(&button)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| request = self.export_menu(ui, status));
                }
                if glyph_button(
                    ui,
                    Glyph::Filter,
                    self.git.filter_open,
                    &t!("git.filter.tooltip"),
                )
                .clicked()
                {
                    self.git.filter_open = !self.git.filter_open;
                    if !self.git.filter_open {
                        self.git.filter.clear();
                    }
                }
                if tree {
                    let all_folded = !directories.is_empty()
                        && directories
                            .iter()
                            .all(|key| self.git.collapsed.contains(key));
                    let (glyph, tip) = if all_folded {
                        (Glyph::Expand, t!("git.view.expand_all"))
                    } else {
                        (Glyph::Collapse, t!("git.view.collapse_all"))
                    };
                    if glyph_button(ui, glyph, false, &tip).clicked() {
                        if all_folded {
                            for key in directories {
                                self.git.collapsed.remove(key);
                            }
                        } else {
                            self.git.collapsed.extend(directories.iter().cloned());
                        }
                    }
                }
            });
        });
        if self.git.filter_open {
            ui.add(
                crate::theme::input(&mut self.git.filter)
                    .hint_text(t!("git.filter.hint"))
                    .desired_width(f32::INFINITY),
            );
        }
        ui.add_space(2.0);
        request
    }

    fn changes_tab(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        status: &Status,
        busy: bool,
    ) -> Option<Action> {
        let sections = [
            (Section::Staged, status.staged.clone()),
            (Section::Changed, status.changed()),
            (Section::Untracked, status.untracked()),
        ];
        let directories: Vec<String> = sections
            .iter()
            .flat_map(|(section, changes)| directory_keys(changes, section.key()))
            .collect();
        if let Some(request) = self.list_toolbar(ui, &directories, None, Some(status)) {
            self.export_changes(status, request.target, ctx);
        }
        self.export_shortcut(ui, status, ctx);
        let height = (ui.available_height() - COMMIT_HEIGHT).max(90.0);
        let selected = self.git.diff.as_ref().and_then(|diff| diff.path.clone());
        let mut action = None;
        let mut click = None;
        egui::ScrollArea::vertical()
            .id_salt("git-changes")
            .auto_shrink([false, false])
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                let mut any = false;
                for (section, changes) in &sections {
                    let shown = filtered(changes, &self.git.filter);
                    if changes.is_empty() {
                        continue;
                    }
                    any = true;
                    let key = format!("section:{}", section.key());
                    let folded = self.git.collapsed.contains(&key);
                    let (fold, all) = section_header(ui, *section, changes.len(), folded, busy);
                    if fold {
                        click = Some(Click::Fold(key));
                    }
                    if all {
                        action = Some(if *section == Section::Staged {
                            Action::UnstageMany(changes.clone())
                        } else {
                            Action::StageMany(changes.clone())
                        });
                    }
                    if folded {
                        continue;
                    }
                    let look = Look {
                        tree: self.preferences.git_tree,
                        scope: section.key(),
                        selected: selected.as_deref(),
                        picked: Some(&self.git.export.selection),
                        checks: Some(*section == Section::Staged),
                        can_discard: *section == Section::Changed,
                        busy,
                        stats: None,
                    };
                    click = file_list(ui, &shown, &look, &self.git.collapsed).or(click.take());
                }
                if !any {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(t!("git.changes.empty"))
                            .color(pal().muted)
                            .size(12.0),
                    );
                }
            });
        match click {
            Some(Click::Toggle(changes, unstage)) => {
                action = Some(if unstage {
                    Action::UnstageMany(changes)
                } else {
                    Action::StageMany(changes)
                });
            }
            Some(Click::Fold(key)) => {
                if !self.git.collapsed.remove(&key) {
                    self.git.collapsed.insert(key);
                }
            }
            Some(Click::Discard(change)) => self.git.confirm = Some(change),
            Some(Click::Pick(path)) => {
                if !self.git.export.selection.remove(&path) {
                    self.git.export.selection.insert(path);
                }
            }
            Some(Click::Open(change, _)) if change.mark == '!' => {
                self.open_conflict(&change.path);
            }
            Some(Click::Open(change, place)) => self.open_diff(&change, place, ctx),
            None => {}
        }
        ui.add_space(6.0);
        self.commit_box(ui, status, busy).or(action)
    }

    /// The message, amend, and the commit buttons.
    fn commit_box(&mut self, ui: &mut Ui, status: &Status, busy: bool) -> Option<Action> {
        let staged = status.staged.len();
        let staged_files = status.count_staged();
        let input = ui.add(
            crate::theme::textarea(&mut self.git.message)
                .hint_text(t!("git.commit.hint"))
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        let message = self.git.message.trim().to_owned();
        let submit = input.has_focus()
            && ui.input(|input| input.key_pressed(Key::Enter) && input.modifiers.command);
        ui.add_space(4.0);
        let before = self.git.amend;
        ui.checkbox(&mut self.git.amend, t!("git.amend"));
        if self.git.amend && !before && self.git.message.trim().is_empty() {
            let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
            if let Some(Ok(text)) = root.map(|root| stash::head_message(&root)) {
                self.git.message = text;
            }
        }
        ui.add_space(4.0);
        let amend = self.git.amend;
        let has_message = !busy && !message.is_empty();
        let ready = has_message && (staged > 0 || amend);
        let label = if amend {
            t!("git.commit.amend_button", count = staged_files).into_owned()
        } else {
            t!("git.commit.button", count = staged_files).into_owned()
        };
        let make = |stage: Vec<Change>, pull: bool, push: Option<bool>| Action::Commit {
            message: message.clone(),
            amend,
            stage,
            pull,
            push,
        };
        let upstream = status.upstream.is_some();
        let mut action = None;
        let (commit, more) = split_button(ui, &label, ready, &t!("git.commit.more"));
        if (commit.clicked() || submit) && ready {
            action = Some(make(Vec::new(), false, None));
        }
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(210.0);
            let items = [
                (
                    t!("git.commit.push"),
                    ready,
                    (Vec::new(), false, Some(upstream)),
                ),
                (
                    t!("git.commit.sync"),
                    ready && upstream,
                    (Vec::new(), true, Some(true)),
                ),
                (
                    t!("git.commit.all"),
                    has_message && !status.work.is_empty(),
                    (status.work.clone(), false, None),
                ),
            ];
            for (label, enabled, (stage, pull, push)) in items {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    action = Some(make(stage, pull, push));
                    ui.close();
                }
            }
        });
        action
    }

    fn stash_tab(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        status: &Status,
        busy: bool,
    ) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(
                crate::theme::input(&mut self.git.stash_message)
                    .hint_text(t!("git.stash.hint"))
                    .desired_width((ui.available_width() - 72.0).max(60.0)),
            );
            let can = !busy && status.count() > 0;
            if ui
                .add_enabled(
                    can,
                    crate::theme::primary(
                        egui::Button::new(t!("git.stash.save")).min_size(egui::vec2(64.0, 31.0)),
                    ),
                )
                .on_disabled_hover_text(t!("git.stash.nothing"))
                .clicked()
            {
                action = Some(Action::StashSave {
                    message: self.git.stash_message.clone(),
                    untracked: false,
                });
            }
        });
        ui.add_space(6.0);
        if self.git.stashes.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new(t!("git.stash.empty"))
                    .color(pal().muted)
                    .size(12.0),
            );
            return action;
        }
        let selected = self.git.stash_open.unwrap_or(0);
        if self.git.stash_open.is_none() {
            self.git.stash_open = Some(0);
        }
        if !self.git.stash_files.contains_key(&selected) && self.git.side_job.is_none() {
            self.request_stash_files(selected, ctx);
        }
        let stashes = self.git.stashes.clone();
        let mut pick = None;
        egui::ScrollArea::vertical()
            .id_salt("git-stash-list")
            .auto_shrink([false, true])
            .max_height(146.0)
            .show(ui, |ui| {
                for entry in &stashes {
                    if stash_row(ui, entry, entry.index == selected).clicked() {
                        pick = Some(entry.index);
                    }
                }
            });
        if let Some(index) = pick {
            self.git.stash_open = Some(index);
        }
        let Some(entry) = self
            .git
            .stashes
            .iter()
            .find(|e| e.index == selected)
            .cloned()
        else {
            return action;
        };
        let listing = self.git.stash_files.get(&selected).cloned();
        let summary = listing.as_ref().map(|listing| {
            (
                format!(
                    "{} · {}",
                    entry.name(),
                    crate::i18n::plural("common.files", listing.files.len())
                ),
                listing.totals(),
            )
        });
        self.list_toolbar(ui, &[], summary.as_ref(), None);
        let height = (ui.available_height() - 104.0).max(60.0);
        let mut click = None;
        egui::ScrollArea::vertical()
            .id_salt("git-stash-files")
            .auto_shrink([false, false])
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                let Some(listing) = &listing else {
                    ui.spinner();
                    return;
                };
                let scope = format!("stash{selected}");
                let look = Look {
                    tree: self.preferences.git_tree,
                    scope: &scope,
                    selected: None,
                    picked: None,
                    checks: None,
                    can_discard: false,
                    busy,
                    stats: Some(&listing.stats),
                };
                click = file_list(ui, &listing.files, &look, &self.git.collapsed);
            });
        match click {
            Some(Click::Fold(key)) => {
                if !self.git.collapsed.remove(&key) {
                    self.git.collapsed.insert(key);
                }
            }
            Some(Click::Open(change, _)) => {
                self.open_stash_diff(selected, change, ctx);
            }
            _ => {}
        }
        ui.add_space(4.0);
        self.stash_actions(ui, selected, busy).or(action)
    }

    /// Apply, pop and drop the chosen stash, or branch from it.
    fn stash_actions(&mut self, ui: &mut Ui, index: usize, busy: bool) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let width = (ui.available_width() - 32.0 - 12.0) / 2.0;
            if ui
                .add_enabled(
                    !busy,
                    crate::theme::primary(
                        egui::Button::new(t!("git.stash.apply")).min_size(egui::vec2(width, 31.0)),
                    ),
                )
                .clicked()
            {
                action = Some(Action::StashApply { index, pop: false });
            }
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(t!("git.stash.pop")).min_size(egui::vec2(width, 31.0)),
                )
                .clicked()
            {
                action = Some(Action::StashApply { index, pop: true });
            }
            if danger_button(ui, &t!("git.stash.drop"), !busy).clicked() {
                action = Some(Action::StashDrop(index));
            }
        });
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(t!("git.stash.branch"))
                    .min_size(egui::vec2(ui.available_width(), 31.0)),
            )
            .clicked()
        {
            self.git.stash_branch = Some((index, String::new()));
        }
        action
    }

    /// The window that asks for the name of the branch a stash becomes.
    pub(crate) fn stash_branch_window(&mut self, ctx: &Context) {
        let Some((index, name)) = &mut self.git.stash_branch else {
            return;
        };
        let index = *index;
        let mut decision = None;
        egui::Window::new(t!("git.stash.branch"))
            .id(egui::Id::unique("git-stash-branch"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("git.stash.branch_name"));
                let input = ui.add(
                    crate::theme::input(name)
                        .hint_text(t!("git.stash.branch_hint"))
                        .desired_width(260.0),
                );
                input.request_focus();
                let ready = !name.trim().is_empty();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            ready,
                            crate::theme::primary(egui::Button::new(t!("git.stash.branch_create"))),
                        )
                        .clicked()
                        || (ready
                            && input.lost_focus()
                            && ui.input(|input| input.key_pressed(Key::Enter)))
                    {
                        decision = Some(true);
                    }
                    if ui.button(t!("common.cancel")).clicked() {
                        decision = Some(false);
                    }
                });
            });
        match decision {
            Some(true) => {
                if let Some((_, name)) = self.git.stash_branch.take() {
                    self.git.error = None;
                    self.guarded_git(
                        Action::StashBranch {
                            index,
                            name: name.trim().to_owned(),
                        },
                        ctx,
                    );
                }
            }
            Some(false) => self.git.stash_branch = None,
            None => {}
        }
    }

    /// Show one file of a stash against the commit it was made on.
    pub(in crate::git) fn open_stash_diff(&mut self, index: usize, change: Change, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let name = self
            .git
            .stashes
            .iter()
            .find(|entry| entry.index == index)
            .map_or_else(|| format!("stash@{{{index}}}"), stash::Stash::name);
        let title = t!("git.diff.stash", name = name.as_str()).into_owned();
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let name = format!("stash@{{{index}}}");
            let result = stash::file_diff(&root, index, &change).map(|text| {
                let mut diff = super::Diff::new(change.path.clone(), &title, &text);
                diff.sides = Some((name, String::new()));
                diff.source = Some(Box::new(super::Source::Stash { index, change }));
                diff
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.git.diff_job = Some(receiver);
        self.git.diff_quiet = false;
    }

    fn request_stash_files(&mut self, index: usize, ctx: &Context) {
        self.spawn_side(ctx, move |root| {
            Side::StashFiles(index, stash::stash_listing(root, index))
        });
    }

    fn spawn_side(&mut self, ctx: &Context, work: impl FnOnce(&Path) -> Side + Send + 'static) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(work(&root));
            ctx.request_repaint();
        });
        self.git.side_job = Some(receiver);
    }

    /// Take in the answer of a stash or comparison lookup.
    pub(super) fn poll_side(&mut self) {
        let Some(side) = self
            .git
            .side_job
            .as_ref()
            .and_then(|job| job.try_recv().ok())
        else {
            return;
        };
        self.git.side_job = None;
        match side {
            Side::StashFiles(index, Ok(listing)) => {
                self.git.stash_files.insert(index, listing);
            }
            Side::StashFiles(_, Err(error)) => self.git.error = Some(error),
            Side::Compare {
                from,
                to,
                files,
                bases,
                infos,
            } => {
                self.git.bases = bases;
                self.git.compare_infos.extend(infos);
                if self.git.compare_from.as_ref() == Some(&from) && self.git.compare_to == to {
                    self.git.compare_files = Some(files);
                }
            }
        }
    }
}

/// A button with a menu arrow joined to it: one rounded rectangle in two sections. Returns the
/// main section and the arrow.
fn split_button(
    ui: &mut Ui,
    label: &str,
    enabled: bool,
    more: &str,
) -> (egui::Response, egui::Response) {
    const ARROW: f32 = 30.0;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 31.0), egui::Sense::hover());
    let main_rect =
        egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - ARROW, rect.max.y));
    let arrow_rect =
        egui::Rect::from_min_max(egui::pos2(rect.right() - ARROW, rect.min.y), rect.max);
    let id = ui.scope_id().with(("git-split", label));
    let main = ui.interact(main_rect, id, egui::Sense::click());
    main.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let arrow = ui.interact(arrow_rect, id.with("more"), egui::Sense::click());
    arrow.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, more));
    let fill = |hovered: bool| {
        let base = if enabled {
            pal().accent
        } else {
            pal().accent.gamma_multiply(0.4)
        };
        if hovered {
            base.lerp_to_gamma(Color32::WHITE, 0.16)
        } else {
            base
        }
    };
    let radius = 8;
    ui.painter().rect_filled(
        main_rect,
        egui::CornerRadius {
            nw: radius,
            sw: radius,
            ne: 0,
            se: 0,
        },
        fill(main.hovered() && enabled),
    );
    ui.painter().rect_filled(
        arrow_rect,
        egui::CornerRadius {
            nw: 0,
            sw: 0,
            ne: radius,
            se: radius,
        },
        fill(arrow.hovered() || egui::Popup::is_any_open(ui.ctx())),
    );
    ui.painter().line_segment(
        [
            egui::pos2(arrow_rect.left(), rect.top() + 6.0),
            egui::pos2(arrow_rect.left(), rect.bottom() - 6.0),
        ],
        Stroke::new(1.0_f32, pal().on_accent.gamma_multiply(0.45)),
    );
    let ink = if enabled {
        pal().on_accent
    } else {
        pal().on_accent.gamma_multiply(0.6)
    };
    let galley = clipped(
        ui,
        label,
        FontId::proportional(13.0),
        ink,
        main_rect.width() - 34.0,
    );
    let left = main_rect.center().x - f32::midpoint(galley.size().x, 22.0);
    let mid = egui::pos2(left + 7.0, main_rect.center().y);
    ui.painter().line(
        vec![
            mid + egui::vec2(-4.5, 0.5),
            mid + egui::vec2(-1.5, 3.5),
            mid + egui::vec2(4.5, -3.5),
        ],
        Stroke::new(1.6_f32, ink),
    );
    paint_text(ui, galley, left + 20.0, main_rect.center().y);
    paint_chevron(ui, arrow_rect.center(), true, pal().on_accent);
    (main, arrow.on_hover_text(more))
}

/// How long ago `time` (seconds since the epoch) was, in the largest fitting unit.
pub(crate) fn ago(time: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0));
    let seconds = (now - time).max(0);
    match seconds {
        0..=59 => t!("git.ago.now").into_owned(),
        60..=3599 => t!("git.ago.minutes", count = seconds / 60).into_owned(),
        3600..=86_399 => t!("git.ago.hours", count = seconds / 3600).into_owned(),
        86_400..=2_591_999 => t!("git.ago.days", count = seconds / 86_400).into_owned(),
        _ => t!("git.ago.months", count = seconds / 2_592_000).into_owned(),
    }
}

fn paint_archive(ui: &Ui, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    let lid = egui::Rect::from_center_size(center + egui::vec2(0.0, -3.5), egui::vec2(14.0, 4.5));
    let body = egui::Rect::from_min_max(
        egui::pos2(center.x - 6.0, lid.bottom()),
        egui::pos2(center.x + 6.0, center.y + 7.0),
    );
    ui.painter()
        .rect_stroke(lid, 1.5, stroke, egui::StrokeKind::Inside);
    ui.painter()
        .rect_stroke(body, 1.5, stroke, egui::StrokeKind::Inside);
    ui.painter().line_segment(
        [
            egui::pos2(center.x - 2.5, body.top() + 3.5),
            egui::pos2(center.x + 2.5, body.top() + 3.5),
        ],
        stroke,
    );
}

/// An icon-only button for a destructive action: red outline, trash can.
fn danger_button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(32.0, 31.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let color = if enabled {
        pal().error
    } else {
        pal().error.gamma_multiply(0.4)
    };
    ui.painter().rect(
        rect,
        8.0,
        if response.hovered() && enabled {
            color.gamma_multiply(0.15)
        } else {
            pal().card
        },
        Stroke::new(1.0_f32, color),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let stroke = Stroke::new(1.3_f32, color);
    ui.painter().line_segment(
        [c + egui::vec2(-6.0, -4.5), c + egui::vec2(6.0, -4.5)],
        stroke,
    );
    ui.painter().line_segment(
        [c + egui::vec2(-2.0, -6.5), c + egui::vec2(2.0, -6.5)],
        stroke,
    );
    ui.painter().line(
        vec![
            c + egui::vec2(-4.5, -4.5),
            c + egui::vec2(-3.8, 6.0),
            c + egui::vec2(3.8, 6.0),
            c + egui::vec2(4.5, -4.5),
        ],
        stroke,
    );
    response.on_hover_text(label)
}

/// A stash in the list: icon, message, branch and age, and its number.
fn stash_row(ui: &mut Ui, entry: &stash::Stash, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::click());
    let title = if entry.message.is_empty() {
        entry.name()
    } else {
        entry.message.clone()
    };
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &title));
    if selected {
        ui.painter().rect_filled(rect, 0.0, pal().active);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().card);
    }
    paint_archive(
        ui,
        egui::pos2(rect.left() + 18.0, rect.center().y),
        if selected {
            pal().active_ink
        } else {
            pal().muted
        },
    );
    let number = clipped(
        ui,
        &format!("{{{}}}", entry.index),
        FontId::monospace(11.0),
        pal().muted,
        50.0,
    );
    let number_width = number.size().x;
    paint_text(
        ui,
        number,
        rect.right() - number_width - 10.0,
        rect.top() + 15.0,
    );
    let room = rect.width() - 38.0 - number_width - 24.0;
    let ink = if selected {
        pal().active_ink
    } else {
        pal().ink
    };
    let text = clipped(ui, &title, FontId::proportional(13.0), ink, room);
    paint_text(ui, text, rect.left() + 36.0, rect.top() + 15.0);
    let branch = entry.branch.as_deref().unwrap_or_default();
    let detail = if branch.is_empty() {
        ago(entry.time)
    } else {
        format!("{branch} · {}", ago(entry.time))
    };
    let galley = clipped(
        ui,
        &detail,
        FontId::proportional(11.5),
        pal().muted,
        rect.width() - 50.0,
    );
    paint_text(ui, galley, rect.left() + 36.0, rect.top() + 32.0);
    response
}

impl Status {
    /// How many distinct files are staged.
    pub(super) fn count_staged(&self) -> usize {
        let mut paths: Vec<_> = self.staged.iter().map(|change| &change.path).collect();
        paths.sort();
        paths.dedup();
        paths.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    fn change(path: &str, mark: char) -> Change {
        Change {
            path: PathBuf::from(path),
            original: None,
            mark,
        }
    }

    fn labels(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Dir {
                    label,
                    depth,
                    files,
                    expanded,
                    ..
                } => format!(
                    "{}{label}/ {}{}",
                    "  ".repeat(*depth),
                    files.len(),
                    if *expanded { "" } else { " folded" }
                ),
                Entry::File { change, depth } => {
                    format!("{}{}", "  ".repeat(*depth), name(&change.path))
                }
            })
            .collect()
    }

    #[test]
    fn tree_groups_files_by_directory_and_joins_single_chains() {
        let changes = [
            change("src/ui/tree_menu.rs", 'A'),
            change("src/ui/sidebar.rs", 'M'),
            change("src/main.rs", 'M'),
            change("Cargo.toml", 'M'),
            change("assets/deep/er/icon.png", 'U'),
        ];
        let rows = tree_rows(&changes, "s", &HashSet::new());
        assert_eq!(
            labels(&rows),
            [
                "assets/deep/er/ 1",
                "  icon.png",
                "src/ 3",
                "  ui/ 2",
                "    sidebar.rs",
                "    tree_menu.rs",
                "  main.rs",
                "Cargo.toml",
            ]
        );
    }

    #[test]
    fn folded_directory_hides_its_children_but_keeps_its_count() {
        let changes = [change("src/a.rs", 'M'), change("src/b.rs", 'M')];
        let collapsed: HashSet<String> = ["s:src".to_owned()].into();
        let rows = tree_rows(&changes, "s", &collapsed);
        assert_eq!(labels(&rows), ["src/ 2 folded"]);
        let again = tree_rows(&changes, "other", &collapsed);
        assert_eq!(labels(&again), ["src/ 2", "  a.rs", "  b.rs"]);
        assert_eq!(directory_keys(&changes, "s"), ["s:src"]);
    }

    #[test]
    fn filter_matches_any_part_of_the_path_ignoring_case() {
        let changes = [change("src/Tree.rs", 'M'), change("docs/readme.md", 'M')];
        assert_eq!(filtered(&changes, "tree").len(), 1);
        assert_eq!(filtered(&changes, "  ").len(), 2);
        assert_eq!(filtered(&changes, "zzz"), []);
    }

    #[test]
    fn long_branch_leaves_room_for_both_sync_buttons() {
        let branch = "feature/".repeat(20);
        let status = Status {
            branch: Some(branch),
            ahead: 12,
            behind: 34,
            ..Status::default()
        };
        for width in [194.0, 340.0] {
            let ctx = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 80.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui_quiet(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let _ = branch_row(
                            ui,
                            None,
                            &status,
                            &[],
                            false,
                            &mut None,
                            &mut crate::git::PullStrategy::default(),
                        );
                    });
            });
            let label = |value: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == value => Some(text),
                        _ => None,
                    })
                    .expect("branch row label")
            };
            let pull = label("↓ 34");
            let push = label("↑ 12");
            assert!(pull.pos.x < push.pos.x);
            assert!(push.pos.x + push.galley.size().x <= width);
            let name = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with("feature/") => {
                        Some(text)
                    }
                    _ => None,
                })
                .expect("branch name");
            assert!(name.galley.elided);
            assert!(name.pos.x + name.galley.size().x <= pull.pos.x);
        }
    }
}
