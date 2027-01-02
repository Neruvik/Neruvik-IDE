use crate::message::Message;
use crate::segmented::Segmented;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use std::sync::Arc;

use super::{
    App, Color32, Context, FontId, Frame, Path, Receiver, RichText, Stroke, Ui, git, history,
    language, mpsc, pal, tools,
};
use crate::button::ActionButton;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub status: char,
    pub binary: bool,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub refs: Vec<String>,
    pub subject: String,
    pub body: String,
    pub files: Vec<FileDiff>,
}

impl Commit {
    pub fn parse(meta: &str, patch: &str) -> Result<Self, String> {
        let fields: Vec<&str> = meta.trim_end_matches('\n').splitn(8, '\u{1f}').collect();
        if fields.len() < 7 {
            return Err(t!("commit.error.read").into_owned());
        }
        Ok(Self {
            hash: fields[0].trim().to_owned(),
            parents: fields[1].split_whitespace().map(str::to_owned).collect(),
            author: fields[2].to_owned(),
            email: fields[3].to_owned(),
            time: fields[4].trim().parse().unwrap_or_default(),
            refs: fields[5]
                .split(", ")
                .filter(|name| !name.trim().is_empty())
                .map(|name| name.trim().to_owned())
                .collect(),
            subject: fields[6].to_owned(),
            body: fields.get(7).map_or("", |body| body.trim()).to_owned(),
            files: parse_patch(patch),
        })
    }

    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

fn strip(path: &str) -> Option<String> {
    (path != "/dev/null").then(|| {
        path.strip_prefix("a/")
            .or_else(|| path.strip_prefix("b/"))
            .unwrap_or(path)
            .to_owned()
    })
}

fn start(part: Option<&str>) -> u32 {
    part.and_then(|part| part.get(1..)?.split(',').next()?.parse().ok())
        .unwrap_or(1)
}

pub fn parse_patch(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest
                .rsplit_once(" b/")
                .map_or(rest, |(_, path)| path)
                .to_owned();
            files.push(FileDiff {
                path,
                status: 'M',
                ..FileDiff::default()
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if file.lines.is_empty() {
            if line.starts_with("new file mode") {
                file.status = 'A';
            } else if line.starts_with("deleted file mode") {
                file.status = 'D';
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.status = 'R';
                file.old_path = Some(from.to_owned());
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.path = to.to_owned();
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                file.binary = true;
            } else if let Some(path) = line.strip_prefix("+++ ") {
                if let Some(path) = strip(path) {
                    file.path = path;
                }
                continue;
            } else if line.starts_with("--- ") || line.starts_with("index ") {
                continue;
            }
        }
        if let Some(header) = line.strip_prefix("@@ ") {
            let mut parts = header.split_whitespace();
            old = start(parts.next());
            new = start(parts.next());
            let context = header.split_once("@@").map_or("", |(_, rest)| rest).trim();
            file.lines.push(Line {
                kind: Kind::Hunk,
                old: None,
                new: None,
                text: context.to_owned(),
            });
            continue;
        }
        if file.lines.is_empty() {
            continue;
        }
        let (kind, rest) = match line.chars().next() {
            Some('+') => (Kind::Added, &line[1..]),
            Some('-') => (Kind::Removed, &line[1..]),
            Some(' ') => (Kind::Context, &line[1..]),
            Some('\\') => continue,
            _ => (Kind::Context, line),
        };
        let (old_number, new_number) = match kind {
            Kind::Added => {
                file.added += 1;
                new += 1;
                (None, Some(new - 1))
            }
            Kind::Removed => {
                file.removed += 1;
                old += 1;
                (Some(old - 1), None)
            }
            _ => {
                old += 1;
                new += 1;
                (Some(old - 1), Some(new - 1))
            }
        };
        file.lines.push(Line {
            kind,
            old: old_number,
            new: new_number,
            text: rest.replace('\t', "    "),
        });
    }
    files
}

pub fn side_by_side(lines: &[Line]) -> Vec<(Option<&Line>, Option<&Line>)> {
    let mut rows = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        match line.kind {
            Kind::Hunk | Kind::Context => {
                rows.push((Some(line), Some(line)));
                index += 1;
            }
            Kind::Added => {
                rows.push((None, Some(line)));
                index += 1;
            }
            Kind::Removed => {
                let removed: Vec<&Line> = lines[index..]
                    .iter()
                    .take_while(|line| line.kind == Kind::Removed)
                    .collect();
                index += removed.len();
                let added: Vec<&Line> = lines[index..]
                    .iter()
                    .take_while(|line| line.kind == Kind::Added)
                    .collect();
                index += added.len();
                for row in 0..removed.len().max(added.len()) {
                    rows.push((removed.get(row).copied(), added.get(row).copied()));
                }
            }
        }
    }
    rows
}

pub struct View {
    pub commit: Option<Result<Commit, String>>,
    selected: usize,
    split: bool,
    job: Option<Receiver<Result<Commit, String>>>,
}

fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn status_label(status: char) -> (std::borrow::Cow<'static, str>, Color32) {
    match status {
        'A' => (t!("commit.status.added"), pal().green),
        'D' => (t!("commit.status.deleted"), pal().error),
        'R' => (t!("commit.status.renamed"), pal().blue),
        _ => (t!("commit.status.modified"), pal().amber),
    }
}

fn tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub(crate) fn date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let (hour, minute) = (
        seconds.rem_euclid(86_400) / 3600,
        seconds.rem_euclid(3600) / 60,
    );
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{day:02}.{month:02}.{year} {hour:02}:{minute:02} UTC")
}

enum Click {
    Copy(String),
    Parent(String),
    Select(usize),
    Split(bool),
    Open(String, u32),
}

impl App {
    pub(super) fn show_commit(&mut self, hash: &str, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();
        let owned = hash.to_owned();
        std::thread::spawn(move || {
            let result =
                git::show(&root, &owned).and_then(|(meta, patch)| Commit::parse(&meta, &patch));
            let _ = tx.send(result);
            ctx_clone.request_repaint();
        });
        let split = self.preferences.diff.layout == crate::diff_view::Layout::Split;
        self.commit_view = Some(View {
            commit: None,
            selected: 0,
            split,
            job: Some(rx),
        });
        self.show_tool(tools::Tool::Commit);
    }

    pub(super) fn commit_window(&mut self, ctx: &Context) {
        if let Some(view) = &mut self.commit_view
            && let Some(result) = view.job.as_ref().and_then(|rx| rx.try_recv().ok())
        {
            view.job = None;
            view.commit = Some(result);
        }
        if let Some(view) = &mut self.commit_view {
            view.split = self.preferences.diff.layout == crate::diff_view::Layout::Split;
        }
        let Some(window) = self.tool_window(tools::Tool::Commit) else {
            return;
        };
        let Some(view) = &self.commit_view else {
            return;
        };
        let mut clicks = Vec::new();
        let mut message_height = self.preferences.commit_message_height;
        let mut resized = false;
        window.show(ctx, |ui| match &view.commit {
            None => {
                ui.spinner();
            }
            Some(Err(error)) => {
                Message::error(error).show(ui);
            }
            Some(Ok(commit)) => {
                resized = commit_header(ui, commit, &mut clicks, &mut message_height);
                ui.add_space(10.0);
                let height = ui.available_height();
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(270.0, height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| file_list(ui, commit, view.selected, &mut clicks),
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        if let Some(file) = commit.files.get(view.selected) {
                            file_diff(ui, file, view.split, &mut clicks);
                        } else {
                            ui.label(RichText::new(t!("commit.no_files")).color(pal().muted));
                        }
                    });
                });
            }
        });
        self.preferences.commit_message_height = message_height;
        if resized {
            self.save_preferences();
        }
        for click in clicks {
            match click {
                Click::Copy(hash) => {
                    ctx.copy_text(hash);
                    self.status = t!("commit.hash_copied").into_owned();
                }
                Click::Parent(hash) => self.show_commit(&hash, ctx),
                Click::Select(index) => {
                    if let Some(view) = &mut self.commit_view {
                        view.selected = index;
                    }
                }
                Click::Split(split) => {
                    if let Some(view) = &mut self.commit_view {
                        view.split = split;
                    }
                    self.preferences.diff.layout = if split {
                        crate::diff_view::Layout::Split
                    } else {
                        crate::diff_view::Layout::Inline
                    };
                    self.save_preferences();
                }
                Click::Open(path, line) => self.open_at(
                    Path::new(&path),
                    language::Position {
                        line: line.saturating_sub(1) as usize,
                        character: 0,
                    },
                ),
            }
        }
    }
}

/// The height of the message of a commit when the person has not chosen one: about 5 lines.
pub const MESSAGE_HEIGHT: f32 = 78.0;
const MESSAGE_RANGE: std::ops::RangeInclusive<f32> = 40.0..=640.0;

/// The message of the commit in a box of the height the person chose, which scrolls and fades out
/// at the bottom when there is more; dragging the border below it changes the height.
/// Gives the new height when the drag ended.
fn message(ui: &mut Ui, body: &str, height: &mut f32) -> bool {
    let output = egui::ScrollArea::vertical()
        .id_salt("commit-message")
        .max_height((*height).clamp(*MESSAGE_RANGE.start(), *MESSAGE_RANGE.end()))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(body).color(pal().muted)).wrap());
        });
    let area = output.inner_rect;
    let more = output.content_size.y - output.state.clamped_offset().y - area.height() > 1.0;
    if more {
        fade(ui, area);
    }
    let handle = egui::Rect::from_min_size(
        egui::pos2(area.left(), area.bottom() + 2.0),
        egui::vec2(area.width(), 8.0),
    );
    ui.allocate_rect(handle, egui::Sense::hover());
    let response = ui.interact(
        handle,
        ui.make_persistent_id("commit-message-border"),
        egui::Sense::drag(),
    );
    if response.drag_started() {
        *height = area.height();
    }
    if response.dragged() {
        *height =
            (*height + response.drag_delta().y).clamp(*MESSAGE_RANGE.start(), *MESSAGE_RANGE.end());
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let color = if response.hovered() || response.dragged() {
        pal().accent
    } else {
        pal().line
    };
    ui.painter().hline(
        handle.x_range(),
        handle.center().y,
        Stroke::new(if response.dragged() { 2.0_f32 } else { 1.0_f32 }, color),
    );
    response.drag_stopped()
}

/// A gradient over the bottom of `area` from clear to the window's own color.
fn fade(ui: &Ui, area: egui::Rect) {
    let band = egui::Rect::from_min_max(
        egui::pos2(area.left(), area.bottom() - 28.0),
        area.right_bottom(),
    );
    let clear = pal().base.gamma_multiply(0.0);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(band.left_top(), clear);
    mesh.colored_vertex(band.right_top(), clear);
    mesh.colored_vertex(band.right_bottom(), pal().base);
    mesh.colored_vertex(band.left_bottom(), pal().base);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn commit_header(ui: &mut Ui, commit: &Commit, clicks: &mut Vec<Click>, height: &mut f32) -> bool {
    let mut resized = false;
    ui.label(
        RichText::new(&commit.subject)
            .size(text::TITLE)
            .strong()
            .color(pal().ink),
    );
    if !commit.body.is_empty() {
        ui.add_space(4.0);
        resized = message(ui, &commit.body, height);
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), 14.0, pal().active);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            initials(&commit.author),
            FontId::proportional(text::SMALL),
            pal().accent,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new(&commit.author).strong().color(pal().ink));
            ui.label(
                RichText::new(format!(
                    "{} · {}",
                    history::ago(commit.time, history::now()),
                    date(commit.time)
                ))
                .size(text::SMALL)
                .color(pal().muted),
            )
            .on_hover_text(&commit.email);
        });
        ui.add_space(16.0);
        if ui
            .add(
                ActionButton::secondary(commit.short())
                    .icon(MenuIcon::Copy)
                    .row(),
            )
            .on_hover_text(t!("commit.copy_hash.tooltip"))
            .clicked()
        {
            clicks.push(Click::Copy(commit.hash.clone()));
        }
        for parent in &commit.parents {
            if ui
                .add(
                    ActionButton::secondary(&parent[..parent.len().min(7)])
                        .icon(MenuIcon::ArrowLeft)
                        .row(),
                )
                .on_hover_text(t!("commit.parent.tooltip"))
                .clicked()
            {
                clicks.push(Click::Parent(parent.clone()));
            }
        }
        for name in &commit.refs {
            ui.label(RichText::new(name).size(text::SMALL).color(pal().green));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (added, removed) = commit
                .files
                .iter()
                .fold((0, 0), |(a, r), file| (a + file.added, r + file.removed));
            ui.label(RichText::new(format!("−{removed}")).color(pal().error));
            ui.label(RichText::new(format!("+{added}")).color(pal().green));
            ui.label(
                RichText::new(format!(
                    "{} ·",
                    crate::i18n::plural("common.files", commit.files.len())
                ))
                .color(pal().muted),
            );
        });
    });
    resized
}

/// The bar of how much of a file's change is added and removed, ending at `right`.
fn change_bar(ui: &Ui, right: f32, y: f32, added: usize, removed: usize) {
    let rect = egui::Rect::from_min_size(egui::pos2(right - 40.0, y - 3.0), egui::vec2(40.0, 6.0));
    let total = (added + removed).max(1) as f32;
    let split = rect.left() + rect.width() * added as f32 / total;
    ui.painter().rect_filled(rect, 3.0, pal().soft_line);
    if added + removed > 0 {
        ui.painter().rect_filled(
            egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom())),
            3.0,
            pal().green,
        );
        ui.painter().rect_filled(
            egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max),
            3.0,
            pal().error,
        );
    }
}

/// Text that starts at `x`, cut off at `limit` where a gradient into `fill` hides its rest.
fn faded_text(ui: &Ui, text: RichText, x: f32, y: f32, limit: f32, fill: Color32) {
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let height = galley.size().y;
    let area = egui::Rect::from_min_max(egui::pos2(x, y - height), egui::pos2(limit, y + height));
    let overflow = x + galley.size().x > limit;
    ui.painter()
        .with_clip_rect(area)
        .galley(egui::pos2(x, y - height / 2.0), galley, pal().ink);
    if overflow {
        let band = egui::Rect::from_min_max(
            egui::pos2(limit - 26.0, area.top()),
            egui::pos2(limit, area.bottom()),
        );
        let clear = fill.gamma_multiply(0.0);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(band.left_top(), clear);
        mesh.colored_vertex(band.right_top(), fill);
        mesh.colored_vertex(band.right_bottom(), fill);
        mesh.colored_vertex(band.left_bottom(), clear);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    }
}

const FILE_ROW: f32 = 46.0;

fn file_list(ui: &mut Ui, commit: &Commit, selected: usize, clicks: &mut Vec<Click>) {
    egui::ScrollArea::vertical()
        .id_salt("commit-files")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, file) in commit.files.iter().enumerate() {
                let (label, color) = status_label(file.status);
                let (name, dir) = file
                    .path
                    .rsplit_once('/')
                    .map_or((file.path.as_str(), ""), |(dir, name)| (name, dir));
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), FILE_ROW),
                    egui::Sense::click(),
                );
                let fill = if index == selected {
                    pal().active
                } else {
                    pal().base
                };
                if index == selected || response.hovered() {
                    let shade = if index == selected { fill } else { pal().hover };
                    ui.painter().rect_filled(rect, 7.0, shade);
                }
                let fill = if index == selected {
                    fill
                } else if response.hovered() {
                    pal().hover
                } else {
                    fill
                };
                let top = rect.top() + 14.0;
                let bottom = rect.top() + 33.0;
                ui.painter().text(
                    egui::pos2(rect.left() + 10.0, top),
                    egui::Align2::LEFT_CENTER,
                    file.status,
                    FontId::monospace(text::CODE),
                    color,
                );
                let right = rect.right() - 10.0;
                change_bar(ui, right, top, file.added, file.removed);
                let counts = format!("+{} \u{2212}{}", file.added, file.removed);
                let galley = ui.painter().layout_no_wrap(
                    counts,
                    FontId::proportional(text::CAPTION),
                    pal().muted,
                );
                let counts_left = right - galley.size().x;
                ui.painter().galley(
                    egui::pos2(counts_left, bottom - galley.size().y / 2.0),
                    galley,
                    pal().muted,
                );
                faded_text(
                    ui,
                    RichText::new(name),
                    rect.left() + 28.0,
                    top,
                    right - 48.0,
                    fill,
                );
                if !dir.is_empty() {
                    faded_text(
                        ui,
                        RichText::new(dir).size(text::CAPTION).color(pal().muted),
                        rect.left() + 28.0,
                        bottom,
                        counts_left - 6.0,
                        fill,
                    );
                }
                response.clone().on_hover_text(label);
                if response.clicked() {
                    clicks.push(Click::Select(index));
                }
            }
        });
}

fn file_diff(ui: &mut Ui, file: &FileDiff, split: bool, clicks: &mut Vec<Click>) {
    ui.horizontal(|ui| {
        let title = match &file.old_path {
            Some(old) => format!("{old} → {}", file.path),
            None => file.path.clone(),
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if file.status != 'D' {
                let first = file
                    .lines
                    .iter()
                    .find(|line| line.kind == Kind::Added)
                    .or_else(|| file.lines.iter().find(|line| line.new.is_some()))
                    .and_then(|line| line.new)
                    .unwrap_or(1);
                let open = ActionButton::secondary(t!("commit.open_file")).toolbar();
                if ui.add(open).clicked() {
                    clicks.push(Click::Open(file.path.clone(), first));
                }
            }
            let mut shown = split;
            let options = [
                (false, t!("commit.view.unified")),
                (true, t!("commit.view.split")),
            ];
            if Segmented::new(t!("commit.view"), options).show(ui, &mut shown) {
                clicks.push(Click::Split(shown));
            }
            // What the buttons leave: a long path is cut off at its end.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(title).monospace().strong().color(pal().ink))
                        .truncate(),
                );
            });
        });
    });
    ui.add_space(6.0);
    diff_body(ui, file, split);
}

/// The lines of one file's change, unified or side by side, in a scrolling frame.
pub(crate) fn diff_body(ui: &mut Ui, file: &FileDiff, split: bool) {
    if file.binary {
        ui.label(RichText::new(t!("commit.binary")).color(pal().muted));
        return;
    }
    if file.lines.is_empty() {
        ui.label(RichText::new(t!("commit.no_content_changes")).color(pal().muted));
        return;
    }
    let font = FontId::monospace(text::SMALL);
    let row = ui.fonts_mut(|fonts| fonts.row_height(&font)) + 2.0 * PAD;
    Frame::new()
        .fill(pal().terminal)
        .corner_radius(8.0)
        .stroke(Stroke::new(1.0_f32, pal().soft_line))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("commit-diff", &file.path, split))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    let width = ui.available_width();
                    if split {
                        for (left, right) in side_by_side(&file.lines) {
                            match left.filter(|line| line.kind == Kind::Hunk) {
                                Some(hunk) => hunk_row(ui, hunk, width, row, &font),
                                None => split_row(ui, (left, right), width, row, &font),
                            }
                        }
                    } else {
                        for line in &file.lines {
                            if line.kind == Kind::Hunk {
                                hunk_row(ui, line, width, row, &font);
                            } else {
                                unified_row(ui, line, width, row, &font);
                            }
                        }
                    }
                });
        });
}

/// Space above and below a line of diff text.
const PAD: f32 = 2.5;
/// Where the text starts in a unified row, after both line numbers and the sign.
const UNIFIED_TEXT: f32 = 112.0;
/// Where the text starts in each half of a side-by-side row, after the line number.
const SPLIT_TEXT: f32 = 54.0;

/// Diff text broken into lines that fit `width`, so nothing is cut off on a small screen.
fn wrapped(ui: &Ui, text: &str, font: &FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    ui.painter()
        .layout(text.to_owned(), font.clone(), color, width.max(40.0))
}

/// A row as tall as its wrapped text, at least one line.
fn allocate_row(ui: &mut Ui, width: f32, row: f32, text_height: f32) -> egui::Rect {
    let height = (text_height + 2.0 * PAD).max(row);
    ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover())
        .0
}

fn colors(kind: Kind) -> (Color32, Color32, &'static str) {
    match kind {
        Kind::Added => (tint(pal().green, 34), pal().green, "+"),
        Kind::Removed => (tint(pal().error, 34), pal().error, "−"),
        _ => (Color32::TRANSPARENT, pal().muted, " "),
    }
}

fn hunk_row(ui: &mut Ui, line: &Line, width: f32, row: f32, font: &FontId) {
    let text = if line.text.is_empty() {
        "⋯".to_owned()
    } else {
        format!("⋯  {}", line.text)
    };
    let galley = wrapped(ui, &text, font, pal().accent, width - 22.0);
    let rect = allocate_row(ui, width, row, galley.size().y);
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter().rect_filled(rect, 0.0, tint(pal().accent, 22));
    ui.painter().galley(
        egui::pos2(rect.left() + 14.0, rect.top() + PAD),
        galley,
        pal().accent,
    );
}

fn number(ui: &Ui, x: f32, y: f32, value: Option<u32>, font: &FontId) {
    if let Some(value) = value {
        ui.painter().text(
            egui::pos2(x, y),
            egui::Align2::RIGHT_CENTER,
            value,
            font.clone(),
            pal().comment,
        );
    }
}

fn unified_row(ui: &mut Ui, line: &Line, width: f32, row: f32, font: &FontId) {
    let galley = wrapped(ui, &line.text, font, pal().ink, width - UNIFIED_TEXT - 8.0);
    let rect = allocate_row(ui, width, row, galley.size().y);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (background, sign_color, sign) = colors(line.kind);
    ui.painter().rect_filled(rect, 0.0, background);
    let y = rect.top() + row / 2.0;
    number(ui, rect.left() + 40.0, y, line.old, font);
    number(ui, rect.left() + 84.0, y, line.new, font);
    ui.painter().text(
        egui::pos2(rect.left() + 96.0, y),
        egui::Align2::LEFT_CENTER,
        sign,
        font.clone(),
        sign_color,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + UNIFIED_TEXT, rect.top() + PAD),
        galley,
        pal().ink,
    );
}

/// The old line on the left and the new one on the right, as tall as the longer of them.
fn split_row(
    ui: &mut Ui,
    (left, right): (Option<&Line>, Option<&Line>),
    width: f32,
    row: f32,
    font: &FontId,
) {
    let half = width / 2.0;
    let layout = |ui: &Ui, line: Option<&Line>| {
        line.map(|line| wrapped(ui, &line.text, font, pal().ink, half - SPLIT_TEXT - 6.0))
    };
    let (old, new) = (layout(ui, left), layout(ui, right));
    let text_height = [&old, &new]
        .into_iter()
        .flatten()
        .map(|galley| galley.size().y)
        .fold(0.0, f32::max);
    let rect = allocate_row(ui, width, row, text_height);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (left_rect, right_rect) = rect.split_left_right_at_x(rect.left() + half);
    half_row(ui, left_rect, left.zip(old), true, row, font);
    half_row(ui, right_rect, right.zip(new), false, row, font);
    ui.painter().vline(
        left_rect.right(),
        rect.y_range(),
        Stroke::new(1.0_f32, pal().soft_line),
    );
}

fn half_row(
    ui: &Ui,
    rect: egui::Rect,
    line: Option<(&Line, Arc<egui::Galley>)>,
    left: bool,
    row: f32,
    font: &FontId,
) {
    let Some((line, galley)) = line else {
        ui.painter()
            .rect_filled(rect, 0.0, tint(pal().soft_line, 90));
        return;
    };
    let (background, _, _) = colors(line.kind);
    ui.painter().rect_filled(rect, 0.0, background);
    number(
        ui,
        rect.left() + 40.0,
        rect.top() + row / 2.0,
        if left { line.old } else { line.new },
        font,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + SPLIT_TEXT, rect.top() + PAD),
        galley,
        pal().ink,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,4 +10,5 @@ fn run() {
 keep
-old
-gone
+new
+more
+extra
\\ No newline at end of file
diff --git a/new.txt b/new.txt
new file mode 100644
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hello
diff --git a/old name.rs b/new name.rs
similarity index 100%
rename from old name.rs
rename to new name.rs
diff --git a/logo.png b/logo.png
deleted file mode 100644
Binary files a/logo.png and /dev/null differ
";

    #[test]
    fn patch_splits_into_files_with_numbers() {
        let files = parse_patch(PATCH);
        assert_eq!(files.len(), 4);
        let a = &files[0];
        assert_eq!(
            (a.path.as_str(), a.status, a.added, a.removed),
            ("src/a.rs", 'M', 3, 2)
        );
        assert_eq!(a.lines[0].kind, Kind::Hunk);
        assert_eq!(a.lines[0].text, "fn run() {");
        assert_eq!((a.lines[1].old, a.lines[1].new), (Some(10), Some(10)));
        assert_eq!(a.lines[2].old, Some(11));
        assert_eq!(a.lines[4].new, Some(11));
        assert_eq!(a.lines[6].new, Some(13));
        assert_eq!(a.lines.len(), 7);
        assert_eq!(
            (files[1].status, files[1].path.as_str(), files[1].added),
            ('A', "new.txt", 1)
        );
        assert_eq!(files[2].status, 'R');
        assert_eq!(files[2].path, "new name.rs");
        assert_eq!(files[2].old_path.as_deref(), Some("old name.rs"));
        assert!(files[3].binary);
        assert_eq!(files[3].status, 'D');
    }

    #[test]
    fn side_by_side_pairs_removed_with_added() {
        let files = parse_patch(PATCH);
        let rows = side_by_side(&files[0].lines);
        let texts: Vec<_> = rows
            .iter()
            .map(|(l, r)| (l.map(|l| l.text.as_str()), r.map(|r| r.text.as_str())))
            .collect();
        assert_eq!(
            texts,
            [
                (Some("fn run() {"), Some("fn run() {")),
                (Some("keep"), Some("keep")),
                (Some("old"), Some("new")),
                (Some("gone"), Some("more")),
                (None, Some("extra")),
            ]
        );
    }

    #[test]
    fn metadata_parses_refs_parents_and_body() {
        let meta = "abcdef1234\u{1f}p1 p2\u{1f}Ada Lovelace\u{1f}ada@example.com\u{1f}1796168400\u{1f}HEAD -> main, tag: v1\u{1f}Subject\u{1f}Body line\n\n";
        let commit = Commit::parse(meta, "").unwrap();
        assert_eq!(commit.short(), "abcdef1");
        assert_eq!(commit.parents, ["p1", "p2"]);
        assert_eq!(commit.refs, ["HEAD -> main", "tag: v1"]);
        assert_eq!(commit.body, "Body line");
        assert_eq!(initials(&commit.author), "AL");
        assert_eq!(date(commit.time), "01.12.2026 23:40 UTC");
        assert!(Commit::parse("broken", "").is_err());
    }
}
