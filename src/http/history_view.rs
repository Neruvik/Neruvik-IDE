//! The history view and the comparison of two responses, drawn as tabs of the editor area.

use super::{
    history::{self, Comparison, Detail, Hunk, Summary},
    plan::{self, Item},
    runner::Step,
    socket_view,
    syntax::{Origin, Protocol},
    view::{header_line, json_line_indented, mono, plain_line_indented, status_color},
};
use crate::button::ActionButton;
use crate::{App, Color32, Context, Frame, PathBuf, RichText, Ui, chrome::text_cell, pal, tools};
use egui::{Align2, FontId, Sense, Stroke};
use neruvik::DATA_DIR;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::SystemTime,
};

const ROW: f32 = crate::theme::row::NORMAL;

/// Which responses the status filter lets through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusFilter {
    #[default]
    Any,
    Success,
    Redirect,
    ClientError,
    ServerError,
    Failed,
}

impl StatusFilter {
    const ALL: [Self; 6] = [
        Self::Any,
        Self::Success,
        Self::Redirect,
        Self::ClientError,
        Self::ServerError,
        Self::Failed,
    ];

    fn label(self) -> String {
        match self {
            Self::Any => t!("http.history.status.any"),
            Self::Success => t!("http.history.status.2xx"),
            Self::Redirect => t!("http.history.status.3xx"),
            Self::ClientError => t!("http.history.status.4xx"),
            Self::ServerError => t!("http.history.status.5xx"),
            Self::Failed => t!("http.history.status.failed"),
        }
        .into_owned()
    }

    fn accepts(self, status: u16) -> bool {
        match self {
            Self::Any => true,
            Self::Success => (200..300).contains(&status),
            Self::Redirect => (300..400).contains(&status),
            Self::ClientError => (400..500).contains(&status),
            Self::ServerError => status >= 500,
            Self::Failed => status == 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DetailTab {
    #[default]
    Request,
    Response,
    /// The messages of a WebSocket session.
    Messages,
    /// The headers of a WebSocket session's handshake.
    Headers,
}

impl DetailTab {
    /// The tab an entry opens on.
    fn first_for(protocol: Protocol) -> Self {
        if protocol == Protocol::WebSocket {
            Self::Messages
        } else {
            Self::Request
        }
    }
}

/// The state of the history tab.
#[derive(Default)]
pub struct View {
    entries: Vec<Summary>,
    filter: String,
    file: Option<String>,
    /// Only the exchanges of this request.
    request: Option<Origin>,
    status: StatusFilter,
    checked: BTreeSet<PathBuf>,
    selected: Option<PathBuf>,
    detail: Option<Detail>,
    tab: DetailTab,
    confirm_clear: bool,
}

impl View {
    fn visible(&self) -> Vec<&Summary> {
        let needle = self.filter.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|entry| self.status.accepts(entry.status))
            .filter(|entry| {
                self.file
                    .as_ref()
                    .is_none_or(|file| *file == entry.origin.file)
            })
            .filter(|entry| {
                self.request
                    .as_ref()
                    .is_none_or(|request| entry.origin.is_same_request(request))
            })
            .filter(|entry| {
                needle.is_empty()
                    || format!(
                        "{} {} {} {} {} {}",
                        entry.origin.title(),
                        entry.origin.environment.as_deref().unwrap_or_default(),
                        entry.method,
                        entry.label(),
                        entry.url,
                        entry.status
                    )
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect()
    }

    /// The addresses in the list.
    #[cfg(test)]
    pub(super) fn shown_urls(&self) -> Vec<&str> {
        self.visible()
            .iter()
            .map(|entry| entry.url.as_str())
            .collect()
    }

    /// Shows an entry beside the list.
    fn select(&mut self, path: PathBuf) {
        self.detail = history::read(&path);
        self.tab = self
            .detail
            .as_ref()
            .map_or_default(|detail| DetailTab::first_for(detail.summary.protocol));
        self.selected = Some(path);
    }

    fn files(&self) -> Vec<String> {
        let files: BTreeSet<&String> = self
            .entries
            .iter()
            .map(|entry| &entry.origin.file)
            .filter(|file| !file.is_empty())
            .collect();
        files.into_iter().cloned().collect()
    }

    /// The requests of the file that is picked, or of every file, each once.
    fn requests(&self) -> Vec<&Origin> {
        let mut requests: BTreeMap<(&str, &str), &Origin> = BTreeMap::new();
        for entry in &self.entries {
            let origin = &entry.origin;
            let picked = self.file.as_ref().is_none_or(|file| *file == origin.file);
            if picked && !origin.title().is_empty() {
                requests.insert((&origin.file, origin.title()), origin);
            }
        }
        requests.into_values().collect()
    }
}

/// What the history tab asked for during a frame.
enum Action {
    Select(PathBuf),
    Toggle(PathBuf),
    ToggleAll(bool),
    Compare,
    Clear,
    Rerun,
    ToHttp,
    AsCurl,
    ShowFile,
    ShowBody,
    ExportHar,
}

pub(super) fn history_dir(root: &std::path::Path) -> PathBuf {
    root.join(DATA_DIR).join(super::har::HISTORY_DIR)
}

impl App {
    /// Opens the history tab, listing the HAR files of the project.
    pub(crate) fn open_http_history(&mut self) {
        self.http.history.get_or_insert_with(View::default);
        self.refresh_http_history();
        if let Some(view) = self.http.history.as_mut() {
            let known: BTreeSet<PathBuf> = view.entries.iter().map(|e| e.path.clone()).collect();
            view.checked.retain(|path| known.contains(path));
            if view
                .selected
                .as_ref()
                .is_some_and(|path| !known.contains(path))
            {
                view.selected = None;
                view.detail = None;
            }
        }
        self.show_tool(tools::Tool::HttpHistory);
    }

    /// Opens the history tab with the exchanges of one request, and one of them.
    pub(super) fn open_http_history_of(&mut self, origin: &Origin, entry: Option<PathBuf>) {
        self.open_http_history();
        let Some(view) = self.http.history.as_mut() else {
            return;
        };
        view.filter.clear();
        view.file = None;
        view.status = StatusFilter::Any;
        view.request = Some(origin.clone());
        if let Some(path) = entry {
            view.select(path);
        }
    }

    /// Lists the history again when its tab is open: a request just added to it.
    pub(super) fn refresh_http_history(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        if let Some(view) = self.http.history.as_mut() {
            let known = std::mem::take(&mut view.entries);
            view.entries = history::refresh(&history_dir(&root), known);
        }
    }

    /// The history tab.
    pub(crate) fn http_history_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let settings = &self.preferences.http;
        let mut limit = crate::i18n::plural("http.history.limit", settings.limit());
        if settings.history_megabytes > 0 {
            limit.push_str(&format!(" · {} MB", settings.history_megabytes));
        }
        let Some(view) = self.http.history.as_mut() else {
            return;
        };
        let mut action = None;
        filter_bar(ui, view, &mut action);
        let selected = view.selected.clone();
        let room = ui.available_rect_before_wrap();
        let width = detail_width(self.preferences.http.history_detail, room.width());
        egui::Panel::right("http-history-detail")
            .exact_size(width)
            .frame(Frame::new().fill(pal().base))
            .show_separator_line(true)
            .show(ui, |ui| detail_panel(ui, view, &mut action));
        entry_list(ui, view, &limit, selected.as_ref(), &mut action);
        self.detail_edge(ui, room, width);
        if let Some(action) = action {
            self.apply_history_action(action, ctx);
        }
    }

    /// The line between the list and the entry, by which the entry gets wider or narrower.
    fn detail_edge(&mut self, ui: &Ui, room: egui::Rect, width: f32) {
        let x = room.right() - width;
        let place = egui::Rect::from_x_y_ranges(x - 3.0..=x + 3.0, room.y_range());
        let id = egui::Id::unique("http-history-detail-edge");
        let cursor = egui::CursorIcon::ResizeHorizontal;
        let edge = crate::ui::tool_windows::line(ui, id, place, true, cursor);
        if let Some(pointer) = edge.interact_pointer_pos().filter(|_| edge.dragged()) {
            let width = detail_width(Some(points(room.right() - pointer.x)), room.width());
            self.preferences.http.history_detail = Some(points(width));
            ui.ctx().request_repaint();
        }
        if edge.drag_stopped() {
            self.save_preferences();
        }
    }

    fn apply_history_action(&mut self, action: Action, ctx: &Context) {
        let Some(view) = self.http.history.as_mut() else {
            return;
        };
        match action {
            Action::Select(path) => view.select(path),
            Action::Toggle(path) => {
                if !view.checked.remove(&path) {
                    view.checked.insert(path);
                }
            }
            Action::ToggleAll(on) => {
                let visible: Vec<PathBuf> = view.visible().iter().map(|e| e.path.clone()).collect();
                for path in visible {
                    if on {
                        view.checked.insert(path);
                    } else {
                        view.checked.remove(&path);
                    }
                }
            }
            Action::Compare => self.compare_checked(),
            Action::Clear => {
                if view.confirm_clear {
                    self.clear_http_history();
                } else {
                    view.confirm_clear = true;
                }
            }
            Action::Rerun => self.rerun_history_entry(ctx),
            Action::ToHttp => self.history_entry_to_http(),
            Action::AsCurl => {
                if let Some(detail) = view.detail.as_ref() {
                    ctx.copy_text(detail.to_curl());
                    self.status = t!("http.history.curl_copied").into_owned();
                }
            }
            Action::ExportHar => self.export_history_har(),
            Action::ShowFile => {
                let path = view.detail.as_ref().map(|d| d.summary.path.clone());
                if let Some(path) = path
                    && let Err(error) = super::system::reveal(&path)
                {
                    self.status = t!("http.response.reveal_failed", error = error).into_owned();
                }
            }
            Action::ShowBody => {
                let file = view.detail.as_ref().and_then(|d| d.response_file.clone());
                let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
                if let (Some(file), Some(root)) = (file, root) {
                    self.open_history_body(&root, &file);
                }
            }
        }
    }

    /// Asks where to save the open entry as a HAR file, and copies it there. The entry is
    /// already masked, so no private value leaves with it.
    fn export_history_har(&mut self) {
        let Some(path) = self
            .http
            .history
            .as_ref()
            .and_then(|view| view.detail.as_ref())
            .map(|detail| detail.summary.path.clone())
        else {
            return;
        };
        // An exchange is `<time>-<method>/exchange.har`: the export is named after the folder.
        let name = if path
            .file_name()
            .is_some_and(|name| name == super::har::EXCHANGE_FILE)
        {
            path.parent().and_then(|folder| folder.file_name())
        } else {
            path.file_name()
        }
        .map(|name| {
            let name = name.to_string_lossy();
            if name.ends_with(".har") {
                name.into_owned()
            } else {
                format!("{name}.har")
            }
        });
        let Some(target) = rfd::FileDialog::new()
            .add_filter("HAR", &["har"])
            .set_file_name(name.unwrap_or_else(|| "session.har".to_owned()))
            .save_file()
        else {
            return;
        };
        self.status = match std::fs::copy(&path, &target) {
            Ok(_) => t!("http.history.har_exported", path = target.display()).into_owned(),
            Err(error) => t!("http.history.har_failed", error = error).into_owned(),
        };
    }

    /// Opens the history with the question that clears it, so that the next click does.
    pub(crate) fn ask_to_clear_http_history(&mut self) {
        self.open_http_history();
        if let Some(view) = self.http.history.as_mut() {
            view.confirm_clear = true;
        }
    }

    fn clear_http_history(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let removed = history::clear(&history_dir(&root));
        self.http.past.expire();
        if let Some(view) = self.http.history.as_mut() {
            *view = View::default();
        }
        self.status = t!("http.history.cleared", count = removed).into_owned();
    }

    fn compare_checked(&mut self) {
        let Some(view) = self.http.history.as_ref() else {
            return;
        };
        let mut picked: Vec<&Summary> = view
            .entries
            .iter()
            .filter(|entry| view.checked.contains(&entry.path))
            .collect();
        // The older exchange is A.
        picked.sort_by_key(|entry| entry.started);
        let details: Vec<Detail> = picked
            .iter()
            .filter_map(|entry| history::read(&entry.path))
            .collect();
        if let [a, b] = details.as_slice() {
            self.http.compare = Some(history::compare(a.clone(), b.clone()));
            self.show_tool(tools::Tool::HttpCompare);
        }
    }

    /// Sends the request of the open entry again, resolved from the file it was written in.
    fn rerun_history_entry(&mut self, ctx: &Context) {
        let Some(detail) = self
            .http
            .history
            .as_ref()
            .and_then(|view| view.detail.clone())
        else {
            return;
        };
        let origin = detail.summary.origin;
        let located = self
            .http_text_of(std::path::Path::new(&origin.file))
            .filter(|_| !origin.file.is_empty())
            .and_then(|text| locate(&text, &origin.name, origin.line));
        let Some(line) = located else {
            self.status = t!("http.history.rerun_missing", file = origin.file).into_owned();
            return;
        };
        let file = PathBuf::from(&origin.file);
        let step = Step::request(file.clone(), line);
        self.begin_http_run(&file, vec![step], false, origin.environment.as_deref(), ctx);
    }

    /// Adds the request of the open entry to the end of the file it came from, or to a new
    /// file when that is gone.
    /// Opens the file of a saved body: in an editor tab when it is text the editor can hold,
    /// otherwise with the program the system has for it.
    fn open_history_body(&mut self, root: &std::path::Path, file: &std::path::Path) {
        let relative = file.strip_prefix(root).unwrap_or(file).to_path_buf();
        let small = std::fs::metadata(file).is_ok_and(|meta| meta.len() <= crate::MAX_FILE);
        let text = std::fs::read(file).is_ok_and(|data| {
            let head = &data[..data.len().min(8192)];
            super::body_file::kind(None, head) == super::body_file::Kind::Text
        });
        if small && text {
            self.open_tab(&relative);
        } else if let Err(error) = super::system::open(file) {
            self.status = t!("http.response.reveal_failed", error = error).into_owned();
        }
    }

    fn history_entry_to_http(&mut self) {
        let Some(detail) = self
            .http
            .history
            .as_ref()
            .and_then(|view| view.detail.clone())
        else {
            return;
        };
        let file = PathBuf::from(&detail.summary.origin.file);
        let exists = !detail.summary.origin.file.is_empty()
            && self.http_text_of(&file).is_some()
            && super::is_http_file(&file);
        if !exists {
            self.create_http_file_with(&detail.to_http());
            return;
        }
        self.open_tab(&file);
        let Some(tab) = self.active.and_then(|index| self.tabs.get_mut(index)) else {
            return;
        };
        if !tab.text.is_empty() && !tab.text.ends_with('\n') {
            tab.text.push('\n');
        }
        if !tab.text.is_empty() {
            tab.text.push('\n');
        }
        let start = tab.text.chars().count();
        tab.text.push_str(&detail.to_http());
        tab.changes += 1;
        tab.queue_jump(start..start);
        self.focus_editor = true;
        self.status = t!("http.history.added", file = file.display()).into_owned();
    }

    /// The comparison tab.
    pub(crate) fn http_compare_ui(&mut self, ui: &mut Ui) {
        let Some(comparison) = self.http.compare.as_ref() else {
            return;
        };
        let (mut swap, mut back) = (false, false);
        Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t!("http.compare.title")).strong().size(15.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        back = ui
                            .add(ActionButton::secondary(t!("http.compare.back")).toolbar())
                            .clicked();
                        swap = ui
                            .add(ActionButton::secondary(t!("http.compare.swap")).toolbar())
                            .clicked();
                    });
                });
                ui.add_space(8.0);
                pills(ui, comparison);
            });
        columns(ui, comparison);
        if swap && let Some(current) = self.http.compare.take() {
            self.http.compare = Some(current.swapped());
        }
        if back {
            self.http.compare = None;
            self.prune_tools();
            self.open_http_history();
        }
    }
}

/// The request line of a request whose name is `name`, the nearest to `line` when several
/// have it, or the one at `line` itself when the name is gone.
fn locate(text: &str, name: &str, line: usize) -> Option<usize> {
    let requests: Vec<(usize, String)> = plan::items(text)
        .into_iter()
        .filter_map(|item| match item {
            Item::Request { line, name } => Some((line, name)),
            Item::Run(_) => None,
        })
        .collect();
    requests
        .iter()
        .filter(|(_, found)| !name.is_empty() && found == name)
        .min_by_key(|(at, _)| at.abs_diff(line))
        .or_else(|| requests.iter().find(|(at, _)| *at == line))
        .map(|(at, _)| *at)
}

/// The least width of the entry beside the list, and of the list.
const LEAST_DETAIL: f32 = 280.0;
const LEAST_LIST: f32 = 320.0;

/// How wide the entry beside the list is in a tab this wide.
fn detail_width(set: Option<u16>, room: f32) -> f32 {
    let usual = (room * 0.42).clamp(340.0, 600.0);
    let most = (room - LEAST_LIST).max(LEAST_DETAIL);
    set.map_or(usual, f32::from).clamp(LEAST_DETAIL, most)
}

/// A width in whole points, as the preferences keep it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a width on the screen, clamped to what the type holds"
)]
fn points(width: f32) -> u16 {
    width.round().clamp(0.0, f32::from(u16::MAX)) as u16
}

/// The list of the requests to choose from, or all of them.
fn request_filter(ui: &mut Ui, view: &mut View) {
    let requests: Vec<Origin> = view.requests().into_iter().cloned().collect();
    let all = t!("http.history.all_requests");
    let shown = view.request.as_ref().map_or(all.as_ref(), Origin::title);
    let combo = egui::ComboBox::from_id_salt("http-history-request")
        .truncate()
        .selected_text(shown.to_owned());
    combo.show_ui(ui, |ui| {
        if ui
            .selectable_label(view.request.is_none(), all.as_ref())
            .clicked()
        {
            view.request = None;
        }
        for request in requests {
            let picked = view
                .request
                .as_ref()
                .is_some_and(|picked| picked.is_same_request(&request));
            let label = ui.selectable_label(picked, request.title());
            if label.on_hover_text(&request.file).clicked() {
                view.request = Some(request);
            }
        }
    });
}

/// The filters of the list: the text, the file, the request and the status.
fn filters(ui: &mut Ui, view: &mut View, typed: f32) {
    let files = view.files();
    ui.add(
        crate::theme::input(&mut view.filter)
            .hint_text(t!("http.history.filter"))
            .desired_width(typed),
    );
    egui::ComboBox::from_id_salt("http-history-file")
        .selected_text(
            view.file
                .clone()
                .unwrap_or_else(|| t!("http.history.all_files").into_owned()),
        )
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut view.file, None, t!("http.history.all_files"));
            for file in files {
                ui.selectable_value(&mut view.file, Some(file.clone()), file);
            }
        });
    // A request of another file would leave the list empty.
    if let (Some(file), Some(request)) = (&view.file, &view.request)
        && request.file != *file
    {
        view.request = None;
    }
    // A long name is cut, so that the box keeps its place.
    let size = egui::vec2(170.0, ui.spacing().interact_size.y);
    ui.allocate_ui(size, |ui| request_filter(ui, view));
    egui::ComboBox::from_id_salt("http-history-status")
        .selected_text(view.status.label())
        .show_ui(ui, |ui| {
            for status in StatusFilter::ALL {
                ui.selectable_value(&mut view.status, status, status.label());
            }
        });
}

/// The buttons at the right end of the filters: compare and clear.
fn list_buttons(ui: &mut Ui, view: &View, action: &mut Option<Action>) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let clear = if view.confirm_clear {
            ActionButton::danger(t!("http.history.clear_confirm"))
        } else {
            ActionButton::danger_outlined(t!("http.history.clear"))
        };
        if ui.add(clear.toolbar()).clicked() {
            *action = Some(Action::Clear);
        }
        let picked = view.checked.len();
        let label = t!("http.history.compare", count = picked);
        let compare = ActionButton::primary(label).toolbar();
        if ui.add(compare.enabled(picked == 2)).clicked() {
            *action = Some(Action::Compare);
        }
    });
}

fn filter_bar(ui: &mut Ui, view: &mut View, action: &mut Option<Action>) {
    /// What the lists and the buttons need beside the text.
    const LISTS: f32 = 470.0;
    const BUTTONS: f32 = 290.0;
    let bar = Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, |ui| {
            let room = ui.available_width();
            ui.set_width(room);
            let one_row = room >= LISTS + BUTTONS + 110.0;
            let taken = if one_row { LISTS + BUTTONS } else { LISTS };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                filters(ui, view, (room - taken).clamp(90.0, 260.0));
                if one_row {
                    list_buttons(ui, view, action);
                }
            });
            if !one_row {
                ui.horizontal(|ui| list_buttons(ui, view, action));
            }
        });
    crate::chrome::bottom_border(ui, bar.response.rect, pal().soft_line);
    if !view.confirm_clear {
        return;
    }
    // Any other click takes the question back.
    if ui.input(|input| input.pointer.any_click()) && action.is_none() {
        view.confirm_clear = false;
    }
}

pub(super) fn clock_text(started: u64) -> String {
    let (_, _, _, hour, minute, second) = history::local_time(started);
    format!("{hour:02}:{minute:02}:{second:02}")
}

pub(super) fn date_text(started: u64) -> String {
    let (year, month, day, ..) = history::local_time(started);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `Today`, `Yesterday` or the date.
fn day_label(started: u64, today: i64) -> String {
    let (year, month, day, ..) = history::local_time(started);
    let days =
        i64::try_from(super::clock::seconds_of(year, i64::from(month), i64::from(day)) / 86_400)
            .unwrap_or(0);
    match today - days {
        0 => t!("http.history.today").into_owned(),
        1 => t!("http.history.yesterday").into_owned(),
        _ => date_text(started),
    }
}

/// How long an exchange took: milliseconds, and `mm:ss` for a stream or a session, which last
/// seconds.
pub(super) fn duration_text(entry: &Summary) -> String {
    if matches!(entry.protocol, Protocol::Sse | Protocol::WebSocket) {
        super::stream_view::clock_text(std::time::Duration::from_millis(entry.elapsed_ms))
    } else {
        format!("{} ms", entry.elapsed_ms)
    }
}

pub(super) fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

enum Line<'a> {
    Day(String),
    Entry(&'a Summary),
}

fn entry_list(
    ui: &mut Ui,
    view: &mut View,
    limit: &str,
    selected: Option<&PathBuf>,
    action: &mut Option<Action>,
) {
    let visible = view.visible();
    let today = history::local_day(SystemTime::now());
    let mut lines: Vec<Line<'_>> = Vec::new();
    let mut last_day = None;
    for entry in &visible {
        let label = day_label(entry.started, today);
        if last_day.as_ref() != Some(&label) {
            lines.push(Line::Day(label.clone()));
            last_day = Some(label);
        }
        lines.push(Line::Entry(entry));
    }
    let total = view.entries.len();
    let all_checked = !visible.is_empty() && visible.iter().all(|e| view.checked.contains(&e.path));
    egui::Panel::bottom("http-history-footer")
        .resizable(false)
        .frame(Frame::new().inner_margin(egui::Margin::symmetric(16, 8)))
        .show(ui, |ui| {
            let text = t!(
                "http.history.footer",
                count = crate::i18n::plural("http.history.entries", total),
                limit = limit
            );
            ui.label(RichText::new(text).size(11.5).color(pal().muted));
        });
    list_header(ui, all_checked, action);
    if lines.is_empty() {
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(RichText::new(t!("http.history.empty")).color(pal().muted));
        });
        return;
    }
    let area = egui::ScrollArea::vertical()
        .id_salt("http-history-rows")
        .auto_shrink([false, false]);
    crate::chrome::show_rows(ui, area, ROW, lines.len(), |ui, range| {
        for line in &lines[range] {
            match line {
                Line::Day(label) => day_row(ui, label),
                Line::Entry(entry) => {
                    entry_row(
                        ui,
                        entry,
                        view.checked.contains(&entry.path),
                        selected,
                        action,
                    );
                }
            }
        }
    });
}

/// Where the columns of the list start.
struct Columns {
    time: f32,
    method: f32,
    name: f32,
    /// None in a list too narrow for it: the name says which request it is.
    url: Option<f32>,
    /// None when even the name has too little room.
    environment: Option<f32>,
    status: f32,
    /// None in a narrow list: the entry beside it says how long it took.
    elapsed: Option<f32>,
    end: f32,
}

impl Columns {
    /// Where the column of the status ends.
    fn status_end(&self) -> f32 {
        self.elapsed.unwrap_or(self.end)
    }

    /// Where the column of the address ends.
    fn url_end(&self) -> f32 {
        self.environment.unwrap_or(self.status)
    }

    /// Where the column of the name ends.
    fn name_end(&self) -> f32 {
        self.url.unwrap_or_else(|| self.url_end())
    }

    fn new(rect: egui::Rect) -> Self {
        let width = rect.width();
        let elapsed = (width >= 420.0).then_some(width - 74.0);
        let status = elapsed.unwrap_or(width) - 54.0;
        let name = 166.0;
        let environment = status - (width * 0.12).clamp(60.0, 130.0);
        let environment = Some(environment).filter(|left| left - name >= 90.0);
        let room = environment.unwrap_or(status) - name;
        let at = |x: f32| rect.left() + x;
        Self {
            time: at(40.0),
            method: at(110.0),
            name: at(name),
            url: (room >= 220.0).then(|| at(name + room * 0.42)),
            environment: environment.map(at),
            status: at(status),
            elapsed: elapsed.map(at),
            end: rect.right(),
        }
    }
}

fn list_header(ui: &mut Ui, all: bool, action: &mut Option<Action>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().panel);
    let at = Columns::new(rect);
    let titles = [
        (Some(at.time), at.method, t!("http.history.col.time")),
        (Some(at.method), at.name, t!("http.history.col.method")),
        (Some(at.name), at.name_end(), t!("http.history.col.name")),
        (at.url, at.url_end(), t!("http.history.col.url")),
        (
            at.environment,
            at.status,
            t!("http.history.col.environment"),
        ),
        (
            Some(at.status),
            at.status_end(),
            t!("http.history.col.status"),
        ),
        (at.elapsed, at.end, t!("http.history.col.elapsed")),
    ];
    for (left, right, title) in titles {
        let Some(left) = left else {
            continue;
        };
        let text = (
            title.to_uppercase(),
            FontId::proportional(10.5),
            pal().muted,
        );
        let place = (left, right - left - 6.0);
        text_cell(ui, rect, place, (&text.0, text.1, text.2));
    }
    let box_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 24.0, rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    if checkbox(ui, box_rect, all, "all") {
        *action = Some(Action::ToggleAll(!all));
    }
}

/// A box the size of `rect`; whether it was clicked.
fn checkbox(ui: &mut Ui, rect: egui::Rect, on: bool, id: &str) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(("http-check", id)), Sense::click());
    let fill = if on { pal().accent } else { pal().base };
    ui.painter().rect(
        rect,
        3,
        fill,
        Stroke::new(1.0, if on { pal().accent } else { pal().muted }),
        egui::StrokeKind::Inside,
    );
    if on {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "✓",
            FontId::proportional(11.0),
            pal().on_accent,
        );
    }
    response.clicked()
}

fn day_row(ui: &mut Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        Align2::LEFT_CENTER,
        label.to_uppercase(),
        FontId::proportional(10.5),
        pal().muted,
    );
}

pub(super) fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => pal().blue,
        "POST" | "SSE" => pal().green,
        "DELETE" => pal().error,
        "PUT" | "PATCH" => pal().amber,
        _ => pal().purple,
    }
}

fn entry_row(
    ui: &mut Ui,
    entry: &Summary,
    checked: bool,
    selected: Option<&PathBuf>,
    action: &mut Option<Action>,
) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::click());
    // What a screen reader says and a QA scenario clicks: `WS /chat`.
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{} {}", entry.label(), entry.target()),
        )
    });
    let is_selected = selected == Some(&entry.path);
    if is_selected {
        ui.painter().rect_filled(rect, 0.0, pal().active);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().hover);
    }
    entry_cells(ui, rect, entry, is_selected);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, pal().soft_line),
    );
    let box_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 24.0, rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    if checkbox(ui, box_rect, checked, &entry.path.to_string_lossy()) {
        *action = Some(Action::Toggle(entry.path.clone()));
    } else if response.clicked() {
        *action = Some(Action::Select(entry.path.clone()));
    }
}

/// The texts of an entry's row.
fn entry_cells(ui: &Ui, rect: egui::Rect, entry: &Summary, selected: bool) {
    let at = Columns::new(rect);
    let target = entry.target();
    // An entry of another tool has no name.
    let name = Some(entry.origin.title())
        .filter(|title| !title.is_empty())
        .unwrap_or(&target);
    let ink = if selected {
        pal().ink
    } else {
        pal().ink.gamma_multiply(0.85)
    };
    let small = FontId::proportional(12.0);
    let (status, status_ink) = if entry.status == 0 {
        (t!("http.run.error").into_owned(), pal().error)
    } else {
        (entry.status.to_string(), status_color(entry.status))
    };
    let elapsed = if entry.status == 0 {
        "—".to_owned()
    } else {
        duration_text(entry)
    };
    let time = clock_text(entry.started);
    let environment = entry.origin.environment.as_deref().unwrap_or("—");
    let method = (
        entry.label(),
        FontId::monospace(10.5),
        method_color(entry.label()),
    );
    let cell = |left: f32, right: f32, text| {
        text_cell(ui, rect, (left, right - left - 8.0), text);
    };
    cell(at.time, at.method, (&time, mono(11.5), pal().muted));
    cell(at.method, at.name, method);
    cell(at.name, at.name_end(), (name, small.clone(), ink));
    if let Some(url) = at.url {
        cell(url, at.url_end(), (&target, mono(12.0), pal().muted));
    }
    let muted = pal().muted;
    if let Some(left) = at.environment {
        cell(left, at.status, (environment, small.clone(), muted));
    }
    cell(
        at.status,
        at.status_end(),
        (&status, small.clone(), status_ink),
    );
    if let Some(left) = at.elapsed {
        cell(left, at.end, (&elapsed, small, muted));
    }
}

/// The foot of the detail: what the exchange is called on disk, and the links that show its files.
fn detail_footer(ui: &mut Ui, detail: &Detail, action: &mut Option<Action>) {
    egui::Panel::bottom("http-history-detail-footer")
        .resizable(false)
        .frame(Frame::new().inner_margin(egui::Margin::symmetric(24, 10)))
        .show(ui, |ui| {
            if detail.summary.protocol == Protocol::WebSocket {
                ui.label(
                    RichText::new(t!("http.history.ws_note"))
                        .size(11.0)
                        .color(pal().muted),
                );
                ui.add_space(6.0);
            }
            // The folder of the exchange, or the file of an older entry.
            let named = if detail
                .summary
                .path
                .file_name()
                .is_some_and(|name| name == super::har::EXCHANGE_FILE)
            {
                detail.summary.path.parent()
            } else {
                Some(detail.summary.path.as_path())
            };
            let path = named
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned());
            ui.label(
                RichText::new(path.unwrap_or_default())
                    .monospace()
                    .size(11.0)
                    .color(pal().muted),
            );
            ui.horizontal(|ui| {
                if ui.link(t!("http.history.show_file")).clicked() {
                    *action = Some(Action::ShowFile);
                }
                if detail.response_file.is_some() {
                    ui.add_space(8.0);
                    if ui.link(t!("http.history.show_body")).clicked() {
                        *action = Some(Action::ShowBody);
                    }
                }
            });
        });
}

fn detail_panel(ui: &mut Ui, view: &mut View, action: &mut Option<Action>) {
    let Some(detail) = view.detail.clone() else {
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(RichText::new(t!("http.history.pick")).color(pal().muted));
        });
        return;
    };
    let summary = &detail.summary;
    Frame::new()
        .inner_margin(egui::Margin::symmetric(24, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let socket = summary.protocol == Protocol::WebSocket;
            // Without a name the request is called by its address, which comes next.
            if summary.origin.template.is_empty() && !summary.origin.name.is_empty() {
                let name = RichText::new(&summary.origin.name).strong().size(15.0);
                ui.add(egui::Label::new(name).truncate());
            }
            let title = if socket {
                format!("{} {}", super::syntax::WEBSOCKET, summary.url)
            } else {
                format!("{} {}", summary.label(), summary.target())
            };
            ui.add(egui::Label::new(RichText::new(title).monospace().size(13.0)).truncate());
            let (year, month, day, ..) = history::local_time(summary.started);
            let mut facts = vec![format!(
                "{year:04}-{month:02}-{day:02} {}",
                clock_text(summary.started)
            )];
            facts.extend(summary.origin.environment.clone());
            facts.push(duration_text(summary));
            if let Some(events) = summary.events {
                facts.push(crate::i18n::plural("http.stream.events", events));
            }
            if let Some(messages) = summary.messages {
                facts.push(crate::i18n::plural("http.ws.messages", messages));
            }
            if let Some(close) = &detail.close {
                facts.push(socket_view::close_text(close));
            }
            if !socket {
                facts.push(size_text(summary.size));
            }
            ui.label(
                RichText::new(facts.join("  ·  "))
                    .size(11.5)
                    .color(pal().muted),
            );
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let rerun = if socket {
                    t!("http.history.reconnect")
                } else {
                    t!("http.history.rerun")
                };
                if ui.add(ActionButton::primary(rerun).toolbar()).clicked() {
                    *action = Some(Action::Rerun);
                }
                if ui
                    .add(ActionButton::secondary(t!("http.history.to_http")).toolbar())
                    .clicked()
                {
                    *action = Some(Action::ToHttp);
                }
                if socket {
                    if ui
                        .add(ActionButton::secondary(t!("http.history.export_har")).toolbar())
                        .clicked()
                    {
                        *action = Some(Action::ExportHar);
                    }
                } else if ui
                    .add(ActionButton::secondary(t!("http.history.as_curl")).toolbar())
                    .clicked()
                {
                    *action = Some(Action::AsCurl);
                }
            });
        });
    tabs(ui, view, summary.protocol);
    detail_footer(ui, &detail, action);
    if detail.summary.protocol == Protocol::WebSocket && view.tab == DetailTab::Messages {
        message_list(ui, &detail);
        return;
    }
    egui::ScrollArea::both()
        .id_salt("http-history-detail-body")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(egui::Margin::symmetric(24, 8))
                .show(ui, |ui| detail_text(ui, view.tab, &detail));
        });
}

/// The messages of a session, one row each; only the rows in sight are laid out.
fn message_list(ui: &mut Ui, detail: &Detail) {
    if detail.messages.is_empty() {
        let text = RichText::new(t!("http.history.no_messages")).color(pal().muted);
        Frame::new()
            .inner_margin(egui::Margin::symmetric(24, 10))
            .show(ui, |ui| ui.label(text));
        return;
    }
    let area = egui::ScrollArea::vertical()
        .id_salt("http-history-messages")
        .auto_shrink([false, false]);
    crate::chrome::show_rows(
        ui,
        area,
        socket_view::ROW,
        detail.messages.len(),
        |ui, range| {
            for message in &detail.messages[range] {
                socket_view::message_row(ui, &message.item());
            }
        },
    );
}

fn tabs(ui: &mut Ui, view: &mut View, protocol: Protocol) {
    let bar = Frame::new()
        .inner_margin(egui::Margin::symmetric(24, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                let labels = if protocol == Protocol::WebSocket {
                    [
                        (DetailTab::Messages, t!("http.history.messages")),
                        (DetailTab::Headers, t!("http.history.headers")),
                    ]
                } else {
                    [
                        (DetailTab::Request, t!("http.history.request")),
                        (DetailTab::Response, t!("http.history.response")),
                    ]
                };
                for (tab, label) in labels {
                    let active = view.tab == tab;
                    let color = if active { pal().ink } else { pal().muted };
                    let response = ui.add(
                        egui::Label::new(RichText::new(label).strong().color(color))
                            .sense(Sense::click()),
                    );
                    if active {
                        let rect = response.rect;
                        ui.painter().hline(
                            rect.x_range(),
                            rect.bottom() + 2.0,
                            Stroke::new(2.0, pal().ink),
                        );
                    }
                    if response.clicked() {
                        view.tab = tab;
                    }
                }
            });
            ui.add_space(6.0);
        });
    crate::chrome::bottom_border(ui, bar.response.rect, pal().soft_line);
}

fn detail_text(ui: &mut Ui, tab: DetailTab, detail: &Detail) {
    ui.spacing_mut().item_spacing.y = 1.0;
    let (first, headers, body) = match tab {
        DetailTab::Headers | DetailTab::Messages => {
            socket_headers(ui, detail);
            return;
        }
        DetailTab::Request => (
            format!("{} {}", detail.summary.method, detail.summary.url),
            &detail.request_headers,
            super::format::pretty_body(
                &detail.request_body,
                detail
                    .request_headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                    .map(|(_, value)| value.as_str()),
            ),
        ),
        DetailTab::Response => (
            if detail.summary.status == 0 {
                detail.summary.error.clone().unwrap_or_default()
            } else {
                format!("HTTP {} {}", detail.summary.status, detail.status_text)
                    .trim_end()
                    .to_owned()
            },
            &detail.response_headers,
            detail.response_pretty(),
        ),
    };
    let color = match tab {
        DetailTab::Request | DetailTab::Headers | DetailTab::Messages => pal().ink,
        DetailTab::Response if detail.summary.status == 0 => pal().error,
        DetailTab::Response => status_color(detail.summary.status),
    };
    ui.add(egui::Label::new(RichText::new(first).monospace().size(12.0).color(color)).wrap());
    for (name, value) in headers {
        ui.add(egui::Label::new(header_line(name, value)).wrap());
    }
    let written = |(name, _): &(String, String)| name.eq_ignore_ascii_case("cookie");
    if tab == DetailTab::Request
        && !detail.request_cookies.is_empty()
        && !headers.iter().any(written)
    {
        // The cookie jar added them.
        let cookies: Vec<String> = detail
            .request_cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        ui.add(egui::Label::new(header_line("Cookie", &cookies.join("; "))).wrap());
    }
    if !body.is_empty() {
        ui.add_space(8.0);
        for line in body.lines() {
            ui.add(egui::Label::new(json_line_indented(line, 12.0, 0.0)).wrap());
        }
    }
    ui.add_space(16.0);
    ui.label(
        RichText::new(t!("http.history.masked"))
            .size(11.0)
            .color(pal().muted),
    );
}

/// The handshake of a session: the request line and headers, then the server's answer.
fn socket_headers(ui: &mut Ui, detail: &Detail) {
    let request = format!("{} {}", super::syntax::WEBSOCKET, detail.summary.url);
    ui.add(egui::Label::new(RichText::new(request).monospace().size(12.0)).wrap());
    for (name, value) in &detail.request_headers {
        ui.add(egui::Label::new(header_line(name, value)).wrap());
    }
    ui.add_space(8.0);
    let status = if detail.summary.status == 0 {
        detail.summary.error.clone().unwrap_or_default()
    } else {
        format!("HTTP {} {}", detail.summary.status, detail.status_text)
            .trim_end()
            .to_owned()
    };
    let color = if detail.summary.status == 0 {
        pal().error
    } else {
        status_color(detail.summary.status)
    };
    ui.add(egui::Label::new(RichText::new(status).monospace().size(12.0).color(color)).wrap());
    for (name, value) in &detail.response_headers {
        ui.add(egui::Label::new(header_line(name, value)).wrap());
    }
    ui.add_space(16.0);
    ui.label(
        RichText::new(t!("http.history.masked"))
            .size(11.0)
            .color(pal().muted),
    );
}

fn pill(ui: &mut Ui, text: String) {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0, pal().soft_line))
        .corner_radius(14)
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0));
        });
}

fn pills(ui: &mut Ui, comparison: &Comparison) {
    let (a, b) = (&comparison.a.summary, &comparison.b.summary);
    let header_changes = history::changes(&comparison.headers);
    let body_changes = history::changes(&comparison.body);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        pill(
            ui,
            t!("http.compare.status", a = a.status, b = b.status).into_owned(),
        );
        pill(
            ui,
            t!("http.compare.time", a = a.elapsed_ms, b = b.elapsed_ms).into_owned(),
        );
        pill(
            ui,
            t!(
                "http.compare.size",
                a = size_text(a.size),
                b = size_text(b.size)
            )
            .into_owned(),
        );
        pill(
            ui,
            t!(
                "http.compare.headers",
                count = crate::i18n::plural("http.compare.changed", header_changes)
            )
            .into_owned(),
        );
        pill(
            ui,
            t!(
                "http.compare.body",
                count = crate::i18n::plural("http.compare.changes", body_changes)
            )
            .into_owned(),
        );
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Same,
    Changed,
}

/// The rows of one side: both sides get the same number, so that rows line up.
fn side_rows(hunks: &[Hunk], left: bool) -> Vec<(String, Tone)> {
    let mut rows = Vec::new();
    for hunk in hunks {
        match hunk {
            Hunk::Same(lines) => rows.extend(lines.iter().map(|line| (line.clone(), Tone::Same))),
            Hunk::Changed { a, b } => {
                let own = if left { a } else { b };
                let height = a.len().max(b.len());
                for at in 0..height {
                    rows.push((own.get(at).cloned().unwrap_or_default(), Tone::Changed));
                }
            }
        }
    }
    rows
}

fn card_title(ui: &mut Ui, letter: &str, color: Color32, detail: &Detail) {
    let summary = &detail.summary;
    let head = Frame::new()
        .fill(pal().card)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 2.0);
                let (badge, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::hover());
                ui.painter().circle_filled(badge.center(), 10.0, color);
                ui.painter().text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    letter,
                    FontId::proportional(11.0),
                    pal().base,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let title = format!("{} {}", summary.method, summary.target());
                    ui.add(
                        egui::Label::new(RichText::new(title).monospace().strong().size(12.0))
                            .truncate(),
                    );
                    let facts = format!(
                        "{}  ·  {}  ·  {} ms",
                        clock_text(summary.started),
                        summary.status,
                        summary.elapsed_ms
                    );
                    ui.label(
                        RichText::new(facts)
                            .monospace()
                            .size(11.0)
                            .color(pal().muted),
                    );
                });
            });
        });
    crate::chrome::bottom_border(ui, head.response.rect, pal().soft_line);
}

fn row_text(ui: &mut Ui, text: &str, tone: Tone, left: bool, header: bool) {
    let tint = match (tone, left) {
        (Tone::Same, _) => Color32::TRANSPARENT,
        (Tone::Changed, true) => pal().error.gamma_multiply(0.2),
        (Tone::Changed, false) => pal().green.gamma_multiply(0.2),
    };
    Frame::new()
        .fill(tint)
        .inner_margin(egui::Margin::symmetric(14, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(18.0);
            let job = match text.split_once(": ") {
                Some((name, value)) if header => header_line(name, value),
                _ if header => plain_line_indented(text, 12.0, 0.0),
                _ => json_line_indented(text, 12.0, 0.0),
            };
            ui.add(egui::Label::new(job).extend());
        });
}

fn section_label(ui: &mut Ui, label: &str) {
    Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(label.to_uppercase())
                    .size(10.5)
                    .strong()
                    .color(pal().muted),
            );
        });
}

fn columns(ui: &mut Ui, comparison: &Comparison) {
    let headers = [
        side_rows(&comparison.headers, true),
        side_rows(&comparison.headers, false),
    ];
    let body = [
        side_rows(&comparison.body, true),
        side_rows(&comparison.body, false),
    ];
    Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("http-compare-body")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    ui.columns(2, |cols| {
                        let sides = [
                            ("A", pal().error, &comparison.a),
                            ("B", pal().green, &comparison.b),
                        ];
                        for (index, (letter, color, detail)) in sides.into_iter().enumerate() {
                            let ui = &mut cols[index];
                            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                            card_title(ui, letter, color, detail);
                            section_label(ui, &t!("http.compare.headers_label"));
                            for (text, tone) in &headers[index] {
                                row_text(ui, text, *tone, index == 0, true);
                            }
                            section_label(ui, &t!("http.compare.body_label"));
                            for (text, tone) in &body[index] {
                                row_text(ui, text, *tone, index == 0, false);
                            }
                        }
                    });
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{
        stream_tests::{app_in, until},
        websocket_tests::{project, until_closed},
    };
    use std::io;

    #[test]
    fn the_entry_beside_the_list_leaves_room_for_both() {
        assert_eq!(detail_width(None, 1000.0), 420.0);
        assert_eq!(detail_width(Some(500), 1000.0), 500.0);
        assert_eq!(detail_width(Some(900), 1000.0), 1000.0 - LEAST_LIST);
        assert_eq!(detail_width(Some(10), 1000.0), LEAST_DETAIL);
        assert_eq!(detail_width(Some(900), 400.0), LEAST_DETAIL);
    }

    /// The titles of the list stay apart in every width, and the address goes when there is no
    /// room for it.
    #[test]
    fn the_columns_of_the_list_stay_in_order() {
        for width in [LEAST_LIST, 480.0, 700.0, 1600.0] {
            let size = egui::vec2(width, ROW);
            let at = Columns::new(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
            let mut lefts = vec![at.time, at.method, at.name];
            lefts.extend(at.url);
            lefts.extend(at.environment);
            lefts.push(at.status);
            lefts.extend(at.elapsed);
            lefts.push(at.end);
            assert!(lefts.windows(2).all(|pair| pair[0] < pair[1]), "{lefts:?}");
            assert_eq!(at.url.is_some(), width > 600.0, "{width}");
        }
    }

    #[test]
    fn the_filter_finds_requests_by_name_and_environment() {
        let entry = |name: &str, environment: &str| Summary {
            path: PathBuf::from(name),
            started: 0,
            method: "GET".into(),
            url: "http://a.test/".into(),
            status: 200,
            error: None,
            elapsed_ms: 1,
            size: 1,
            origin: Origin {
                file: "api.http".into(),
                name: name.into(),
                environment: Some(environment.into()),
                ..Origin::default()
            },
            protocol: Protocol::Http,
            events: None,
            messages: None,
        };
        let mut view = View {
            entries: vec![entry("Library", "dev"), entry("Details", "prod")],
            ..View::default()
        };
        for (needle, count) in [("librar", 1), ("PROD", 1), ("a.test", 2), ("nothing", 0)] {
            view.filter = needle.into();
            assert_eq!(view.visible().len(), count, "{needle}");
        }
        view.filter.clear();
        assert_eq!(view.requests().len(), 2);
        view.request = Some(entry("Library", "prod").origin);
        assert_eq!(view.visible().len(), 1);
    }

    /// A closed session of the history is read back as a session: it opens on its messages, can
    /// be written into a `.http` file, and starts again from the file it came from.
    #[test]
    fn a_session_of_the_history_opens_on_its_messages_and_can_be_written_and_reconnected()
    -> io::Result<()> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = std::thread::spawn(move || {
            let mut all = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().expect("a connection");
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                    .expect("a timeout");
                let mut socket = tungstenite::accept(stream).expect("a handshake");
                let mut seen = crate::http::websocket_tests::Seen::default();
                until_closed(&mut socket, &mut seen);
                all.extend(seen.messages);
            }
            all
        });
        let dir = project(
            &format!("WEBSOCKET ws://127.0.0.1:{port}/chat\n\nhello\n"),
            "",
        )?;
        let (mut app, ctx) = app_in(dir.path(), "chat.http");
        app.start_http(0, None, &ctx);
        until(&mut app, &ctx, "the message", |app| {
            app.http.socket.as_ref().is_some_and(|view| view.count == 1)
        });
        app.stop_http_stream();
        until(&mut app, &ctx, "the close", |app| app.http.job.is_none());

        app.open_http_history();
        let path = app
            .http
            .history
            .as_ref()
            .and_then(|view| view.entries.first())
            .map(|entry| entry.path.clone())
            .expect("the session is in the history");
        app.apply_history_action(Action::Select(path), &ctx);
        let view = app.http.history.as_ref().expect("the history");
        assert_eq!(view.tab, DetailTab::Messages);
        let detail = view.detail.as_ref().expect("a detail");
        assert_eq!(detail.summary.label(), "WS");
        assert!(detail.messages.iter().any(|m| m.data == b"hello"));

        // Written back, the request is added to the file it came from.
        app.apply_history_action(Action::ToHttp, &ctx);
        let text = app.tabs[app.active.expect("a tab")].text.clone();
        let written = format!("WEBSOCKET ws://127.0.0.1:{port}/chat\n\nhello\n");
        assert_eq!(text.matches(&written).count(), 2, "{text}");

        // Reconnect starts the request of the file again.
        app.apply_history_action(Action::Rerun, &ctx);
        until(&mut app, &ctx, "the second session", |app| {
            app.http.socket.as_ref().is_some_and(|view| view.count == 1)
        });
        app.stop_http_stream();
        until(&mut app, &ctx, "the second close", |app| {
            app.http.job.is_none()
        });
        assert_eq!(server.join().expect("the server"), ["hello", "hello"]);
        assert_eq!(
            crate::http::har::files(&dir.path().join(".neruvik/http/history")).len(),
            2
        );
        Ok(())
    }
}
