use super::{
    App, Context, Document, Duration, FontId, HashMap, Instant, Key, LayoutJob, Path, PathBuf,
    Receiver, RichText, TextFormat, TryRecvError, Ui, Workspace, chrome,
    encoding::{self, Encoding},
    file_badge, fs, language, mpsc, name, open_problem, pal, workspace,
};
use crate::button::{ActionButton, IconButton};
use crate::drop_down::{Choice as Listed, DropDown};
use crate::list_row::ListRow;
use crate::segmented::Segmented;
use crate::text_field::TextField;
use crate::theme::row;
use crate::theme::text;
use crate::tool_window::{self, ToolWindow};
use crate::ui::menu_icons::MenuIcon;
use regex::{Regex, RegexBuilder};
use std::io::Read as _;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub const LIMIT: usize = 1000;
const PREVIEW: usize = 80;

/// The largest file that is searched, and whose matches are replaced. Larger than what the editor
/// edits, so that logs and data are found, and small enough that a few of them do not hold a
/// search up.
const SEARCHED_FILE: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Options {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

pub struct Hit {
    pub path: PathBuf,
    pub position: language::Position,
    pub before: String,
    pub found: String,
    pub after: String,
    /// Characters in the whole match, which may span lines.
    pub length: usize,
}

pub enum Event {
    Hits(Vec<Hit>),
    Done {
        truncated: bool,
        elapsed: Duration,
        /// Files the search had to leave out.
        skipped: Skipped,
    },
}

/// Why a file was left out of a search or a replacement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    TooLarge,
    UnknownEncoding,
    Unreadable,
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            Self::TooLarge => t!("search.skip.too_large"),
            Self::UnknownEncoding => t!("search.skip.unknown_encoding"),
            Self::Unreadable => t!("search.skip.unreadable"),
        })
    }
}

/// Files left out of a search or a replacement: an exact count plus the first
/// few paths, so a project full of unreadable files does not pile up memory.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    total: usize,
    sample: Vec<(PathBuf, Skip)>,
}

impl Skipped {
    /// Most paths kept; the tooltip shows these and the status line names fewer.
    const SAMPLE: usize = 20;

    fn push(&mut self, path: PathBuf, why: Skip) {
        self.total += 1;
        if self.sample.len() < Self::SAMPLE {
            self.sample.push((path, why));
        }
    }

    fn is_empty(&self) -> bool {
        self.total == 0
    }

    fn clear(&mut self) {
        self.total = 0;
        self.sample.clear();
    }
}

/// A file as the search and the replacement see it.
enum Contents {
    /// With the line endings it has on disk.
    Text(String, Encoding),
    /// Not text: an image, an archive, a compiled file. Left out silently.
    Binary,
    Skipped(Skip),
}

pub struct Search {
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub fn pattern(query: &str, options: Options) -> Result<Regex, regex::Error> {
    let body = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    let body = if options.whole_word {
        format!(r"\b(?:{body})\b")
    } else {
        body
    };
    RegexBuilder::new(&body)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .crlf(true)
        .size_limit(1 << 20)
        .build()
}

pub fn masks(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(|mask| mask.trim().replace('\\', "/").to_lowercase())
        .filter(|mask| !mask.is_empty())
        .collect()
}

pub fn matches_mask(masks: &[String], path: &Path) -> bool {
    if masks.is_empty() {
        return true;
    }
    let full = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let file = full.rsplit('/').next().unwrap_or(&full);
    masks.iter().any(|mask| {
        let target = if mask.contains('/') { &full } else { file };
        glob(mask, target)
    })
}

/// Whether `text` matches a mask where `*` stands for any run of characters and `?`
/// for one character. A mismatch after a star retries from that star one character
/// further, so the time is O(mask × text) however many stars the mask has.
pub(crate) fn glob(mask: &str, text: &str) -> bool {
    let mask: Vec<char> = mask.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut m, mut t) = (0, 0);
    // The mask position after the last star, and where in the text it matched from.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match mask.get(m) {
            Some('*') => {
                m += 1;
                star = Some((m, t));
            }
            Some(&c) if c == '?' || c == text[t] => {
                m += 1;
                t += 1;
            }
            _ => {
                let Some((after, from)) = star else {
                    return false;
                };
                m = after;
                t = from + 1;
                star = Some((after, t));
            }
        }
    }
    mask[m..].iter().all(|&c| c == '*')
}

fn search_text(pattern: &Regex, path: &Path, text: &str, hits: &mut Vec<Hit>, room: usize) {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    for found in pattern.find_iter(text) {
        if hits.len() >= room {
            return;
        }
        if found.is_empty() {
            continue;
        }
        let line = starts.partition_point(|&start| start <= found.start()) - 1;
        let line_end = text[starts[line]..]
            .find(['\r', '\n'])
            .map_or(text.len(), |end| starts[line] + end);
        let before = &text[starts[line]..found.start()];
        let shown: String = before
            .trim_start()
            .chars()
            .rev()
            .take(PREVIEW / 2)
            .collect();
        let matched = found.as_str();
        let first = matched.split(['\r', '\n']).next().unwrap_or_default();
        let (found_text, after) = if first.len() < matched.len() {
            (format!("{first}⏎…"), String::new())
        } else {
            (
                first.chars().take(PREVIEW).collect(),
                text[found.end()..line_end].chars().take(PREVIEW).collect(),
            )
        };
        hits.push(Hit {
            path: path.to_path_buf(),
            position: language::Position {
                line,
                character: before.encode_utf16().count(),
            },
            before: shown.chars().rev().collect(),
            found: found_text,
            after,
            length: matched.replace("\r\n", "\n").chars().count(),
        });
    }
}

/// Replace every match; plain queries insert the replacement literally, regex queries expand `$1`.
pub fn replace_text(
    pattern: &Regex,
    text: &str,
    replacement: &str,
    regex: bool,
) -> (String, usize) {
    let count = pattern
        .find_iter(text)
        .filter(|found| !found.is_empty())
        .count();
    if count == 0 {
        return (text.to_owned(), 0);
    }
    let replaced = if regex {
        pattern.replace_all(text, replacement)
    } else {
        pattern.replace_all(text, regex::NoExpand(replacement))
    };
    (replaced.into_owned(), count)
}

/// How much of a file too large to search is checked for a NUL byte.
const BINARY_PREFIX: u64 = 8192;

/// Whether the start of the file has a NUL byte, as in an image or an archive.
fn starts_binary(path: &Path) -> Option<bool> {
    let mut prefix = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(BINARY_PREFIX)
        .read_to_end(&mut prefix)
        .ok()?;
    Some(prefix.contains(&0))
}

fn read(path: &Path) -> Contents {
    match path.metadata() {
        Ok(metadata) if metadata.len() > SEARCHED_FILE => {
            return match starts_binary(path) {
                Some(true) => Contents::Binary,
                Some(false) => Contents::Skipped(Skip::TooLarge),
                None => Contents::Skipped(Skip::Unreadable),
            };
        }
        Ok(_) => {}
        Err(_) => return Contents::Skipped(Skip::Unreadable),
    }
    let Ok(bytes) = fs::read(path) else {
        return Contents::Skipped(Skip::Unreadable);
    };
    match encoding::decode(&bytes) {
        Ok((text, encoding)) => Contents::Text(text, encoding),
        Err(open_problem::Kind::Binary) => Contents::Binary,
        Err(_) => Contents::Skipped(Skip::UnknownEncoding),
    }
}

/// Wake the UI at most this often while a search streams results.
const REPAINT_EVERY: Duration = Duration::from_millis(50);

pub fn start(
    root: PathBuf,
    files: Vec<PathBuf>,
    open: HashMap<PathBuf, String>,
    pattern: Regex,
    masks: Vec<String>,
    ctx: Context,
) -> Search {
    let (sender, events) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut total = 0;
        let mut skipped = Skipped::default();
        let mut repainted = started;
        for path in files {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if !matches_mask(&masks, &path) {
                continue;
            }
            let owned;
            let text = match open.get(&path) {
                Some(text) => text,
                None => match read(&root.join(&path)) {
                    Contents::Text(text, _) => {
                        owned = text;
                        &owned
                    }
                    Contents::Binary => continue,
                    Contents::Skipped(why) => {
                        skipped.push(path, why);
                        continue;
                    }
                },
            };
            let mut hits = Vec::new();
            search_text(&pattern, &path, text, &mut hits, LIMIT + 1 - total);
            total += hits.len();
            if !hits.is_empty() && sender.send(Event::Hits(hits)).is_err() {
                return;
            }
            if repainted.elapsed() >= REPAINT_EVERY {
                ctx.request_repaint();
                repainted = Instant::now();
            }
            if total > LIMIT {
                break;
            }
        }
        let _ = sender.send(Event::Done {
            truncated: total > LIMIT,
            elapsed: started.elapsed(),
            skipped,
        });
        ctx.request_repaint();
    });
    Search { events, cancel }
}

enum Choice {
    Open(usize),
    Replace,
    ChooseDirectory,
}

/// What the project search looks for.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// Text inside files.
    #[default]
    Code,
    /// File names and paths.
    Files,
}

/// Which files the project search looks in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Project,
    OpenTabs,
    Directory(PathBuf),
}

impl Scope {
    fn candidates(&self, workspace: &Workspace, tabs: &[Document]) -> Vec<PathBuf> {
        match self {
            Self::Project => workspace.files.clone(),
            Self::OpenTabs => tabs.iter().map(|tab| tab.relative.clone()).collect(),
            Self::Directory(folder) => {
                let files = &workspace.files;
                let start = files.partition_point(|path| path <= folder);
                files[start..]
                    .iter()
                    .take_while(|path| path.starts_with(folder))
                    .cloned()
                    .collect()
            }
        }
    }

    fn includes_open_tab(&self, path: &Path) -> bool {
        match self {
            Self::Directory(folder) => path.starts_with(folder),
            Self::Project | Self::OpenTabs => true,
        }
    }
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub focus: bool,
    /// The keyboard is in the field with what to look for.
    typing: bool,
    pub kind: Kind,
    pub query: String,
    pub replace: Option<String>,
    pub masks: String,
    pub scope: Scope,
    pub options: Options,
    pub hits: Vec<Hit>,
    pub paths: Vec<PathBuf>,
    pub selected: usize,
    pub running: Option<Search>,
    pub error: Option<String>,
    pub finished: Option<(bool, Duration)>,
    /// Files the last search could not look into.
    pub skipped: Skipped,
}

impl Panel {
    fn has_query(&self) -> bool {
        !self.query.trim().is_empty()
            || (self.kind == Kind::Files
                && self.masks.split(',').any(|part| !part.trim().is_empty()))
    }

    fn count(&self) -> usize {
        if self.kind == Kind::Files {
            self.paths.len()
        } else {
            self.hits.len().min(LIMIT)
        }
    }

    fn status(&self, indexing: bool) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if !self.has_query() {
            return if self.kind == Kind::Files {
                t!("search.status.type_name").into_owned()
            } else {
                t!("search.status.type_code").into_owned()
            };
        }
        if indexing {
            return t!("search.status.indexing").into_owned();
        }
        if self.running.is_some() {
            return t!("search.status.searching", count = self.count()).into_owned();
        }
        match self.finished {
            _ if self.count() == 0 && self.skipped.is_empty() => {
                t!("search.status.no_results").into_owned()
            }
            Some(_) if self.count() == 0 => t!(
                "search.status.no_results_skipped",
                files = crate::i18n::plural("search.skipped_files", self.skipped.total)
            )
            .into_owned(),
            Some((truncated, elapsed)) => format!(
                "{}{} · {} ms{}",
                self.count(),
                if truncated { "+" } else { "" },
                elapsed.as_millis(),
                if self.skipped.is_empty() {
                    String::new()
                } else {
                    t!(
                        "search.status.skipped",
                        files = crate::i18n::plural("search.skipped_files", self.skipped.total)
                    )
                    .into_owned()
                }
            ),
            None => self.count().to_string(),
        }
    }
}

impl App {
    pub(super) fn open_project_search(&mut self, ctx: &Context, query: Option<String>) {
        if matches!(self.search.scope, Scope::Directory(_)) {
            self.search.scope = Scope::Project;
        }
        self.open_search(ctx, query);
    }

    /// Open code search for a folder already known to be relative to the project root.
    pub(super) fn open_folder_search(&mut self, ctx: &Context, folder: PathBuf) {
        self.search.kind = Kind::Code;
        self.search.scope = Scope::Directory(folder);
        self.open_search(ctx, None);
    }

    fn open_search(&mut self, ctx: &Context, query: Option<String>) {
        if self.preferences.search_pinned {
            self.panels.show(crate::Dock::Search);
        } else {
            self.search.open = true;
        }
        self.search.focus = true;
        if let Some(query) = query {
            self.search.query = query;
            self.search.kind = Kind::Code;
        }
        self.restart_search(ctx);
    }

    fn choose_search_directory(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let directory = match &self.search.scope {
            Scope::Directory(folder) => workspace.root().join(folder),
            _ => workspace.root().to_path_buf(),
        };
        if let Some(path) = rfd::FileDialog::new()
            .set_directory(directory)
            .pick_folder()
        {
            self.set_search_directory(ctx, &path);
        }
    }

    fn set_search_directory(&mut self, ctx: &Context, path: &Path) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let folder = dunce::canonicalize(path)
            .ok()
            .filter(|path| path.is_dir())
            .and_then(|path| {
                path.strip_prefix(workspace.root())
                    .ok()
                    .map(Path::to_path_buf)
            });
        if let Some(folder) = folder {
            self.search.scope = if folder.as_os_str().is_empty() {
                Scope::Project
            } else {
                Scope::Directory(folder)
            };
            self.search.focus = true;
            self.restart_search(ctx);
        } else {
            self.search.error = Some(t!("search.scope.directory_outside").into_owned());
        }
    }

    pub(super) fn restart_search(&mut self, ctx: &Context) {
        let panel = &mut self.search;
        panel.running = None;
        panel.hits.clear();
        panel.paths.clear();
        panel.error = None;
        panel.finished = None;
        panel.skipped.clear();
        panel.selected = 0;
        let Some(workspace) = &self.workspace else {
            return;
        };
        if !panel.has_query() {
            return;
        }
        let filters = masks(&panel.masks);
        let candidates = panel.scope.candidates(workspace, &self.tabs);
        if panel.kind == Kind::Files {
            let started = Instant::now();
            let query = panel.query.trim().to_lowercase();
            let glob_query = query.contains(['*', '?']).then(|| masks(&query));
            let mut paths: Vec<_> = candidates
                .into_iter()
                .filter(|path| {
                    matches_mask(&filters, path)
                        && glob_query.as_ref().map_or_else(
                            || {
                                query.is_empty()
                                    || path.to_string_lossy().to_lowercase().contains(&query)
                            },
                            |patterns| matches_mask(patterns, path),
                        )
                })
                .collect();
            paths.sort_by_cached_key(|path| {
                (
                    !name(path).to_lowercase().starts_with(&query),
                    path.components().count(),
                    path.clone(),
                )
            });
            let truncated = paths.len() > LIMIT;
            paths.truncate(LIMIT);
            panel.paths = paths;
            panel.finished = Some((truncated, started.elapsed()));
            return;
        }
        match pattern(&panel.query, panel.options) {
            Ok(regex) => {
                let open = self
                    .tabs
                    .iter()
                    .filter(|tab| tab.editable() && panel.scope.includes_open_tab(&tab.relative))
                    .map(|tab| (tab.relative.clone(), tab.text.clone()))
                    .collect();
                panel.running = Some(start(
                    workspace.root().to_path_buf(),
                    candidates,
                    open,
                    regex,
                    filters,
                    ctx.clone(),
                ));
            }
            Err(_) => panel.error = Some(t!("search.error.invalid_regex").into_owned()),
        }
    }

    fn poll_search(&mut self) {
        let panel = &mut self.search;
        let Some(running) = &panel.running else {
            return;
        };
        loop {
            match running.events.try_recv() {
                Ok(Event::Hits(hits)) => panel.hits.extend(hits),
                Ok(Event::Done {
                    truncated,
                    elapsed,
                    skipped,
                }) => {
                    panel.finished = Some((truncated, elapsed));
                    panel.skipped = skipped;
                    panel.running = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    panel.running = None;
                    return;
                }
            }
        }
    }

    fn open_search_result(&mut self, index: usize) {
        if self.search.kind == Kind::Files {
            if let Some(path) = self.search.paths.get(index).cloned() {
                self.search.open = false;
                self.open_tab(&path);
            }
        } else if let Some(hit) = self.search.hits.get(index) {
            let (path, position, length) = (hit.path.clone(), hit.position, hit.length);
            self.search.open = false;
            self.open_at_selection(&path, position, length);
        }
    }

    /// Replace every match of the current query in the searched files.
    /// Unsaved tabs change only in the editor; other files are written to disk.
    pub(super) fn replace_in_project(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let panel = &self.search;
        let Some(replacement) = panel.replace.clone() else {
            return;
        };
        if panel.kind == Kind::Files || panel.query.trim().is_empty() {
            return;
        }
        let Ok(regex) = pattern(&panel.query, panel.options) else {
            self.search.error = Some(t!("search.error.invalid_regex").into_owned());
            return;
        };
        let masks = masks(&panel.masks);
        let root = workspace.root().to_path_buf();
        let candidates = panel.scope.candidates(workspace, &self.tabs);
        let (mut total, mut files, mut failed) = (0, 0, Vec::new());
        let mut skipped = Skipped::default();
        for path in candidates.iter().filter(|path| matches_mask(&masks, path)) {
            if let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|tab| &tab.relative == path && tab.dirty())
            {
                let (text, count) =
                    replace_text(&regex, &tab.text, &replacement, panel.options.regex);
                if count > 0 {
                    tab.text = text;
                    tab.changes += 1;
                    tab.view.highlight = None;
                    total += count;
                    files += 1;
                }
                continue;
            }
            let full = root.join(path);
            let (text, encoding) = match read(&full) {
                Contents::Text(text, encoding) => (text, encoding),
                Contents::Binary => continue,
                Contents::Skipped(why) => {
                    skipped.push(path.clone(), why);
                    continue;
                }
            };
            let (text, count) = replace_text(&regex, &text, &replacement, panel.options.regex);
            if count == 0 {
                continue;
            }
            let written = encoding
                .encode(&text)
                .map_err(std::io::Error::other)
                .and_then(|disk| workspace::write_atomic(&full, &disk));
            if let Err(error) = written {
                failed.push(format!("{}: {error}", path.display()));
                continue;
            }
            total += count;
            files += 1;
            if let Some(tab) = self.tabs.iter_mut().find(|tab| &tab.relative == path) {
                let _ = tab.reload(&full);
            }
        }
        let mut status = if failed.is_empty() {
            t!(
                "search.replaced",
                occurrences = crate::i18n::plural("search.occurrences", total),
                files = crate::i18n::plural("search.in_files", files)
            )
            .into_owned()
        } else {
            t!(
                "search.replaced_errors",
                occurrences = crate::i18n::plural("search.occurrences", total),
                files = crate::i18n::plural("search.in_files", files),
                errors = failed.join(", ")
            )
            .into_owned()
        };
        if !skipped.is_empty() {
            status.push_str(&t!(
                "search.replaced_skipped",
                files = skipped_names(&skipped)
            ));
        }
        self.status = status;
        self.git.wanted = true;
        self.make = None;
        self.http.collection = None;
        self.restart_search(ctx);
    }

    pub(super) fn project_search(&mut self, ctx: &Context) {
        if !self.search.open {
            return;
        }
        self.poll_search();
        let mut visible = true;
        let mut chosen = None;
        let shortcut = if cfg!(target_os = "macos") {
            "⌘ Shift F"
        } else {
            "Ctrl Shift F"
        };
        let mut pin = false;
        ToolWindow::new("project_search", t!("search.window.title"), 760.0)
            .pin(t!("search.pin"), &mut pin)
            .beside(shortcut)
            .top(98.0)
            .show(ctx, &mut visible, |ui| {
                chosen = self.search_body(ui, ctx, false);
            });
        self.search.open &= visible;
        if !self.search.open {
            self.search.running = None;
        }
        self.search_chosen(chosen.as_ref(), ctx);
        if pin {
            self.pin_search(true);
        }
    }

    /// Makes the search a panel, or takes it back to its window. What was found stays.
    pub(crate) fn pin_search(&mut self, pinned: bool) {
        self.preferences.search_pinned = pinned;
        self.save_preferences();
        self.search.open = !pinned;
        self.search.focus = true;
        if pinned {
            self.panels.show(crate::Dock::Search);
        } else {
            self.panels.hide(crate::Dock::Search);
        }
    }

    /// The search as a panel: what to look for at the left, what was found beside it.
    pub(crate) fn search_view(&mut self, ui: &mut Ui, ctx: &Context) {
        self.poll_search();
        let chosen = self.search_body(ui, ctx, true);
        self.search_chosen(chosen.as_ref(), ctx);
    }

    fn search_chosen(&mut self, chosen: Option<&Choice>, ctx: &Context) {
        match chosen {
            Some(Choice::Open(index)) => self.open_search_result(*index),
            Some(Choice::Replace) => self.replace_in_project(ctx),
            Some(Choice::ChooseDirectory) => self.choose_search_directory(ctx),
            None => {}
        }
    }

    /// What to look for and what was found, below each other, or beside each other in a panel.
    fn search_body(&mut self, ui: &mut Ui, ctx: &Context, wide: bool) -> Option<Choice> {
        if !wide {
            let asked = self.search.fields(ui);
            tool_window::rule(ui);
            return self.search_found(ui, ctx, asked, false);
        }
        let area = ui.available_rect_before_wrap();
        let width = (area.width() * 0.5).clamp(220.0, 500.0).min(area.width());
        let (left, right) = area.split_left_right_at_x(area.left() + width);
        let mut part = |rect: egui::Rect, name| {
            let layout = egui::Layout::top_down(egui::Align::Min);
            let builder = egui::UiBuilder::new()
                .id_salt(name)
                .max_rect(rect)
                .layout(layout);
            let mut part = ui.new_child(builder);
            // With room for the ring of a field.
            part.set_clip_rect(rect.expand(3.0).intersect(ui.clip_rect()));
            part.spacing_mut().item_spacing.y = crate::theme::control::GAP;
            part
        };
        let mut fields = part(left.with_max_x(left.right() - 12.0), "fields");
        let mut found = part(right.with_min_x(right.left() + 12.0), "found");
        let asked = egui::ScrollArea::vertical()
            .show(&mut fields, |ui| {
                let ring = egui::Margin::same(2);
                egui::Frame::new()
                    .inner_margin(ring)
                    .show(ui, |ui| self.search.fields(ui))
                    .inner
            })
            .inner;
        let line = egui::Stroke::new(1.0_f32, pal().line);
        ui.painter().vline(right.left(), area.y_range(), line);
        ui.advance_cursor_after_rect(area);
        self.search_found(&mut found, ctx, asked, true)
    }

    fn search_found(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        asked: Asked,
        wide: bool,
    ) -> Option<Choice> {
        let icons = self.icon_atlas.clone();
        let atlas = icons.as_ref();
        let Asked {
            changed,
            choose_directory,
            replace_now,
        } = asked;
        if changed {
            self.restart_search(ctx);
        }
        if choose_directory {
            return Some(Choice::ChooseDirectory);
        }
        let indexing = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some());
        let panel = &mut self.search;
        // While replacing, Enter and the arrows belong to the replacement field.
        // In a panel they are only for the search while something is typed in it.
        let keys = !replace_now && (!wide || panel.typing);
        let highest = if wide {
            (ui.available_height() - FOOTER).max(40.0)
        } else {
            420.0
        };
        let clicked = panel.results(ui, atlas, keys, highest);
        let chosen = if replace_now {
            Some(Choice::Replace)
        } else {
            clicked
        };
        tool_window::footer(ui, |ui| {
            let status = ui.label(
                RichText::new(panel.status(indexing))
                    .size(text::CAPTION)
                    .color(pal().muted),
            );
            if !panel.skipped.is_empty() {
                status.on_hover_text(skipped_list(&panel.skipped));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(t!("search.footer.enter_opens"))
                        .size(text::CAPTION)
                        .color(pal().muted),
                );
            });
        });
        chosen
    }
}

/// What the fields of the search ask for.
#[derive(Clone, Copy)]
struct Asked {
    changed: bool,
    choose_directory: bool,
    replace_now: bool,
}

/// The room of the line with the count, below what was found.
const FOOTER: f32 = 32.0;

/// One line per skipped file with the reason, at most [`SKIPPED_SHOWN`] of them.
fn skipped_list(skipped: &Skipped) -> String {
    let mut lines: Vec<String> = skipped
        .sample
        .iter()
        .take(SKIPPED_SHOWN)
        .map(|(path, why)| format!("{} ({why})", path.display()))
        .collect();
    if skipped.total > SKIPPED_SHOWN {
        lines.push(t!("search.skipped.more", count = skipped.total - SKIPPED_SHOWN).into_owned());
    }
    format!("{}\n{}", t!("search.skipped.title"), lines.join("\n"))
}

/// The first few skipped files with reasons, on one line for the status bar.
fn skipped_names(skipped: &Skipped) -> String {
    let named: Vec<String> = skipped
        .sample
        .iter()
        .take(SKIPPED_NAMED)
        .map(|(path, why)| format!("{} ({why})", path.display()))
        .collect();
    let mut line = named.join(", ");
    if skipped.total > SKIPPED_NAMED {
        line.push(' ');
        line.push_str(&t!(
            "search.skipped.more",
            count = skipped.total - SKIPPED_NAMED
        ));
    }
    line
}

/// Skipped files listed in the search status tooltip.
const SKIPPED_SHOWN: usize = Skipped::SAMPLE;

/// Skipped files named in the one-line replacement status.
const SKIPPED_NAMED: usize = 5;

impl Panel {
    /// What to look for, where, and what to put in its place.
    fn fields(&mut self, ui: &mut Ui) -> Asked {
        let mut changed = self.kind_row(ui);
        changed |= self.query_row(ui);
        let replace_now = self.kind == Kind::Code && self.replace_row(ui);
        let (filters, choose_directory) = self.filter_row(ui);
        Asked {
            changed: changed || filters,
            choose_directory,
            replace_now,
        }
    }

    /// Code or Files, with the shortcut on the right; true when the kind changed.
    fn kind_row(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            let kinds = [
                (Kind::Code, t!("search.kind.code")),
                (Kind::Files, t!("search.kind.files")),
            ];
            if Segmented::new(t!("search.kind"), kinds).show(ui, &mut self.kind) {
                self.focus = true;
                changed = true;
            }
        });
        changed
    }

    fn query_row(&mut self, ui: &mut Ui) -> bool {
        let files = self.kind == Kind::Files;
        let field = TextField::search(&mut self.query);
        let input = ui.add(if files {
            field.hint(t!("search.query.files_hint"))
        } else {
            field.hint(t!("search.query.code_hint")).code()
        });
        if std::mem::take(&mut self.focus) {
            input.request_focus();
        }
        // Enter takes the keyboard from the field in the same frame.
        self.typing = input.has_focus() || input.lost_focus();
        input.changed()
    }

    /// The replacement field when replacing is on; true to replace every hit now.
    fn replace_row(&mut self, ui: &mut Ui) -> bool {
        let regex = self.options.regex;
        let count = self.hits.len().min(LIMIT);
        let enabled = count > 0 && self.running.is_none();
        let label = if matches!(self.finished, Some((true, _))) {
            t!("search.replace.all_truncated", count = count)
        } else {
            t!("search.replace.all", count = count)
        };
        let Some(replacement) = &mut self.replace else {
            return false;
        };
        let mut replace_now = false;
        ui.horizontal(|ui| {
            let field = ui.add(
                TextField::new(replacement)
                    .hint(if regex {
                        t!("search.replace.hint_regex")
                    } else {
                        t!("search.replace.hint")
                    })
                    .width(ui.available_width() - 192.0)
                    .code(),
            );
            let button = ui
                .add_enabled(enabled, ActionButton::secondary(label))
                .on_hover_text(t!("search.replace.tooltip"));
            let entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            replace_now = button.clicked() || (entered && enabled);
        });
        replace_now
    }

    /// Draw the search filters and report edits and requests to pick a directory.
    fn filter_row(&mut self, ui: &mut Ui) -> (bool, bool) {
        let mut changed = false;
        let mut choose_directory = false;
        ui.horizontal_wrapped(|ui| {
            let project = Listed::new(Some(Scope::Project), t!("search.scope.project"));
            let tabs = Listed::new(Some(Scope::OpenTabs), t!("search.scope.open_tabs"));
            // Without a scope it asks for a directory.
            let directory = Listed::new(None, t!("search.scope.choose_directory"));
            let chosen = match &self.scope {
                Scope::Directory(_) => None,
                scope => Some(scope.clone()),
            };
            let list = DropDown::new(t!("search.scope"), [project, tabs, directory]);
            let list = if chosen.is_none() {
                list.shown(t!("search.scope.directory"))
            } else {
                list
            };
            match list.draw(ui, &chosen).picked {
                Some(Some(scope)) if scope != self.scope => {
                    self.scope = scope;
                    changed = true;
                }
                Some(None) => choose_directory = true,
                _ => {}
            }
            changed |= ui
                .add(
                    TextField::new(&mut self.masks)
                        .hint(t!("search.masks.hint"))
                        .width(150.0),
                )
                .on_hover_text(t!("search.masks.tooltip"))
                .changed();
            if self.kind == Kind::Code {
                changed |= self.match_options(ui);
            }
        });
        if let Scope::Directory(folder) = &self.scope {
            let path = folder.to_string_lossy();
            ui.add(egui::Label::new(path.as_ref()).truncate())
                .on_hover_text(path.as_ref());
        }
        (changed, choose_directory)
    }

    fn match_options(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let options = &mut self.options;
        for (flag, label, hint) in [
            (
                &mut options.case_sensitive,
                "Aa",
                t!("search.option.case.tooltip"),
            ),
            (
                &mut options.whole_word,
                "W",
                t!("search.option.word.tooltip"),
            ),
            (&mut options.regex, ".*", t!("search.option.regex.tooltip")),
        ] {
            let button = ActionButton::toggle(label, *flag).toolbar().name(&*hint);
            if ui.add(button).on_hover_text(hint).clicked() {
                *flag = !*flag;
                changed = true;
            }
        }
        let replace = t!("search.replace.toggle.tooltip");
        let replace = IconButton::new(MenuIcon::SwapHorizontal, replace);
        if ui.add(replace.selected(self.replace.is_some())).clicked() {
            self.replace = match self.replace {
                Some(_) => None,
                None => Some(String::new()),
            };
        }
        changed
    }

    /// The hits or files, moved through with the arrows; the one clicked or entered.
    fn results(
        &mut self,
        ui: &mut Ui,
        atlas: Option<&egui::TextureHandle>,
        keys: bool,
        highest: f32,
    ) -> Option<Choice> {
        let count = self.count();
        self.selected = self.selected.min(count.saturating_sub(1));
        let mut scroll = false;
        let mut chosen = None;
        if count > 0 && keys {
            ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    self.selected = (self.selected + 1) % count;
                    scroll = true;
                } else if input.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    self.selected = (self.selected + count - 1) % count;
                    scroll = true;
                }
                // Not left for the editor, which gets the keyboard with the file.
                if input.consume_key(egui::Modifiers::NONE, Key::Enter) {
                    chosen = Some(Choice::Open(self.selected));
                }
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("project-search-results")
            .max_height(highest)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for index in 0..count {
                    let selected = self.selected == index;
                    let response = match self.kind {
                        Kind::Files => {
                            let path = &self.paths[index];
                            chrome::TreeStyle { atlas, depth: 0 }.file(
                                ui,
                                path,
                                &path.display().to_string(),
                                selected,
                                None,
                            )
                        }
                        Kind::Code => hit_row(ui, &self.hits[index], selected),
                    };
                    if selected && scroll {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if response.clicked() {
                        chosen = Some(Choice::Open(index));
                    }
                }
            });
        chosen
    }
}

fn hit_row(ui: &mut Ui, hit: &Hit, selected: bool) -> egui::Response {
    code_result_row(
        ui,
        &hit.path,
        hit.position,
        [&hit.before, &hit.found, &hit.after],
        selected,
    )
}

pub(crate) fn code_result_row(
    ui: &mut Ui,
    path: &Path,
    position: language::Position,
    [before, found, after]: [&str; 3],
    selected: bool,
) -> egui::Response {
    let file = name(path);
    let look = ListRow::new().height(row::TALL).selected(selected);
    let said = format!(
        "{}:{} {before}{found}{after}",
        path.display(),
        position.line.saturating_add(1)
    );
    let (rect, response) = look.show(ui, &said);
    let painter = ui
        .painter()
        .with_clip_rect(rect.shrink(4.0).intersect(ui.clip_rect()));
    let top = rect.top() + 13.0;
    let (badge, color) = file_badge(path);
    painter.text(
        egui::pos2(rect.left() + 10.0, top),
        egui::Align2::LEFT_CENTER,
        badge,
        FontId::monospace(text::CAPTION),
        color,
    );
    let coordinates = painter.text(
        egui::pos2(rect.right() - 10.0, top),
        egui::Align2::RIGHT_CENTER,
        format!(
            "{}:{}",
            position.line.saturating_add(1),
            position.character.saturating_add(1)
        ),
        FontId::proportional(text::CAPTION),
        pal().muted,
    );
    let mut title_clip = painter.clip_rect();
    title_clip.max.x = title_clip.max.x.min(coordinates.left() - 8.0);
    let title_painter = painter.with_clip_rect(title_clip);
    let title = title_painter.text(
        egui::pos2(rect.left() + 36.0, top),
        egui::Align2::LEFT_CENTER,
        &file,
        FontId::proportional(text::BODY),
        look.ink(),
    );
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        title_painter.text(
            egui::pos2(title.right() + 8.0, top),
            egui::Align2::LEFT_CENTER,
            folder.display().to_string(),
            FontId::proportional(text::CAPTION),
            pal().muted,
        );
    }
    let mut job = LayoutJob::default();
    let font = FontId::monospace(text::SMALL);
    let plain = TextFormat::simple(font.clone(), pal().muted);
    job.append(before, 0.0, plain.clone());
    job.append(
        found,
        0.0,
        TextFormat {
            background: pal().hover,
            ..TextFormat::simple(font, pal().ink)
        },
    );
    job.append(after, 0.0, plain);
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    painter.galley(
        egui::pos2(rect.left() + 36.0, rect.bottom() - 21.0),
        galley,
        pal().ink,
    );
    response.on_hover_text(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use std::io;

    fn run(search: &Search) -> (Vec<Hit>, bool) {
        let mut hits = Vec::new();
        loop {
            match search.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Hits(batch) => hits.extend(batch),
                Event::Done { truncated, .. } => return (hits, truncated),
            }
        }
    }

    #[test]
    fn patterns_follow_the_search_flags() {
        let literal = pattern("a.b", Options::default()).unwrap();
        assert!(literal.is_match("x A.B y"));
        assert!(!literal.is_match("axb"));
        let case = pattern(
            "Product",
            Options {
                case_sensitive: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(case.is_match("Product"));
        assert!(!case.is_match("product"));
        let word = pattern(
            "find",
            Options {
                whole_word: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(word.is_match("$this->find()"));
        assert!(!word.is_match("finder"));
        let regex = Options {
            regex: true,
            ..Options::default()
        };
        assert!(
            pattern(r"products_v\d+", regex)
                .unwrap()
                .is_match("products_v3")
        );
        assert!(pattern("(", regex).is_err());
    }

    #[test]
    fn masks_match_names_and_paths() {
        let list = masks(" *.php, src/*.rs ,");
        assert!(matches_mask(&list, Path::new("app/Search/Product.PHP")));
        assert!(matches_mask(&list, Path::new("src/main.rs")));
        assert!(!matches_mask(&list, Path::new("crates/a/main.rs")));
        assert!(!matches_mask(&list, Path::new("README.md")));
        assert!(matches_mask(&masks(""), Path::new("README.md")));
        assert!(matches_mask(&masks("?ain.rs"), Path::new("main.rs")));
    }

    #[test]
    fn background_search_reads_disk_and_unsaved_tabs() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/a.php"), "<?php\n// ó😺 needle here\n")?;
        fs::write(root.join("src/b.rs"), "fn needle() {}\n")?;
        fs::write(root.join("src/c.php"), "saved text\n")?;
        fs::write(root.join("src/bin.php"), "needle\0")?;
        let files = ["src/a.php", "src/b.rs", "src/c.php", "src/bin.php"].map(PathBuf::from);
        let open = HashMap::from([(PathBuf::from("src/c.php"), "unsaved needle\n".to_owned())]);
        let ctx = Context::default();
        let search = start(
            root.to_path_buf(),
            files.to_vec(),
            open,
            pattern("NEEDLE", Options::default()).unwrap(),
            masks("*.php"),
            ctx,
        );
        let (hits, truncated) = run(&search);
        assert!(!truncated);
        let found: Vec<_> = hits.iter().map(|hit| hit.path.clone()).collect();
        assert_eq!(found, ["src/a.php", "src/c.php"].map(PathBuf::from));
        assert_eq!(hits[0].position.line, 1);
        assert_eq!(hits[0].position.character, 7);
        assert_eq!(hits[0].before, "// ó😺 ");
        assert_eq!(hits[0].found, "needle");
        assert_eq!(hits[0].after, " here");
        Ok(())
    }

    #[test]
    fn results_open_the_file_at_the_match() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::write(
            root.join("src/Search.php"),
            "<?php\n\n$index = 'products_v3';\n",
        )?;
        fs::write(root.join("src/Other.php"), "<?php\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some())
        {
            assert!(Instant::now() < deadline);
            editor.poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }

        editor.open_project_search(&ctx, Some("PRODUCTS_V3".into()));
        while editor.search.running.is_some() {
            assert!(Instant::now() < deadline);
            editor.poll_search();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(editor.search.hits.len(), 1);
        editor.open_search_result(0);
        assert!(!editor.search.open);
        let active = editor.active.expect("result opens a tab");
        assert_eq!(
            editor.tabs[active].relative,
            PathBuf::from("src/Search.php")
        );
        assert_eq!(
            editor.tabs[active]
                .pending_destination()
                .map(|jump| jump.start),
            Some("<?php\n\n$index = '".chars().count())
        );

        editor.search.kind = Kind::Files;
        editor.search.query = "other".into();
        editor.restart_search(&ctx);
        assert_eq!(editor.search.paths, [PathBuf::from("src/Other.php")]);
        editor.search.scope = Scope::OpenTabs;
        editor.restart_search(&ctx);
        assert!(editor.search.paths.is_empty(), "{:?}", editor.search.paths);
        Ok(())
    }

    #[test]
    fn project_extension_filter_limits_content_and_file_search() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let rust = Path::new("sample.rs");
        let markdown = Path::new("sample.md");
        for file in [rust, markdown] {
            fs::write(project.path().join(file), "needle")?;
        }
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(project.path(), &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor
            .workspace
            .as_ref()
            .expect("project")
            .indexing
            .is_some()
        {
            assert!(Instant::now() < deadline);
            editor.poll_indexing(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        // The project shortcut must search contents even after a file-name search.
        editor.search.kind = Kind::Files;
        editor.search.masks = "*.rs".into();
        editor.search.query = "needle".into();
        let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let input = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Key {
                    key: Key::F,
                    physical_key: Some(Key::F),
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run_ui_quiet(input, |ui| editor.shortcuts(ui.ctx()));
        while editor.search.running.is_some() {
            assert!(Instant::now() < deadline);
            editor.poll_search();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(editor.search.hits.len(), 1);
        assert_eq!(editor.search.hits[0].path, rust);
        editor.search.kind = Kind::Files;
        editor.search.query.clear();
        editor.restart_search(&ctx);
        assert_eq!(editor.search.paths, [rust]);
        assert!(editor.search.status(false).starts_with("1 "));
        editor.search.masks.clear();
        editor.search.query = "*.rs".into();
        editor.restart_search(&ctx);
        assert_eq!(editor.search.paths, [rust]);
        editor.search.masks = "*.md".into();
        editor.restart_search(&ctx);
        assert!(editor.search.paths.is_empty(), "{:?}", editor.search.paths);
        editor.search.query.clear();
        editor.search.masks = " , ".into();
        editor.restart_search(&ctx);
        assert!(editor.search.paths.is_empty(), "{:?}", editor.search.paths);
        Ok(())
    }

    #[test]
    fn directory_scope_applies_to_results_and_replacement() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let disk = Path::new("src/needle.rs");
        let open = Path::new("src/nested/needle.rs");
        let sibling = Path::new("src-other/needle.rs");
        let masked = Path::new("src/needle.md");
        for (path, text) in [
            (disk, "needle"),
            (open, "saved"),
            (sibling, "needle"),
            (masked, "needle"),
        ] {
            let full = root.join(path);
            fs::create_dir_all(full.parent().expect("fixture parent"))?;
            fs::write(full, text)?;
        }
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some())
        {
            assert!(
                Instant::now() < deadline,
                "the project did not finish indexing"
            );
            editor.poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        editor.open_tab(open);
        let tab = editor.active.expect("fixture tab");
        editor.tabs[tab].text = "unsaved needle".into();
        editor.search.query = "needle".into();
        editor.search.masks = "*.rs".into();
        editor.set_search_directory(&ctx, &root.join("src"));

        while editor.search.running.is_some() {
            assert!(
                Instant::now() < deadline,
                "the scoped search did not finish"
            );
            editor.poll_search();
            std::thread::sleep(Duration::from_millis(10));
        }
        let hits: Vec<_> = editor
            .search
            .hits
            .iter()
            .map(|hit| hit.path.as_path())
            .collect();
        assert_eq!(hits, [disk, open]);

        editor.search.kind = Kind::Files;
        editor.restart_search(&ctx);
        assert_eq!(
            editor.search.paths,
            [disk.to_path_buf(), open.to_path_buf()]
        );
        editor.set_search_directory(&ctx, root.parent().expect("temporary directory parent"));
        assert!(editor.search.error.is_some());
        assert_eq!(editor.search.scope, Scope::Directory("src".into()));

        editor.search.kind = Kind::Code;
        editor.search.replace = Some("updated".into());
        editor.replace_in_project(&ctx);
        assert_eq!(fs::read_to_string(root.join(disk))?, "updated");
        assert_eq!(editor.tabs[tab].text, "unsaved updated");
        assert_eq!(fs::read_to_string(root.join(open))?, "saved");
        assert_eq!(fs::read_to_string(root.join(sibling))?, "needle");
        assert_eq!(fs::read_to_string(root.join(masked))?, "needle");
        editor.open_project_search(&ctx, None);
        assert_eq!(editor.search.scope, Scope::Project);
        Ok(())
    }

    #[test]
    fn matches_can_span_lines() {
        let regex = Options {
            regex: true,
            ..Options::default()
        };
        let text = "fn a() {\r\n    call();\r\n}\r\nlast\r\n";
        let mut hits = Vec::new();
        search_text(
            &pattern(r"\{\s+call", regex).unwrap(),
            Path::new("a.rs"),
            text,
            &mut hits,
            10,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].position.line, 0);
        assert_eq!(hits[0].position.character, 7);
        assert_eq!(hits[0].found, "{⏎…");
        assert_eq!(hits[0].length, "{\n    call".chars().count());
        let mut hits = Vec::new();
        search_text(
            &pattern(r"^last$", regex).unwrap(),
            Path::new("a.rs"),
            text,
            &mut hits,
            10,
        );
        assert_eq!(hits[0].position.line, 3);
        assert_eq!(hits[0].after, "");
    }

    #[test]
    fn replacement_is_literal_unless_regex() {
        let plain = pattern("a$1", Options::default()).unwrap();
        assert_eq!(
            replace_text(&plain, "xa$1 A$1", "$0", false),
            ("x$0 $0".to_owned(), 2)
        );
        let regex = pattern(
            r"v(\d+)",
            Options {
                regex: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(
            replace_text(&regex, "products_v3", "w${1}0", true),
            ("products_w30".to_owned(), 1)
        );
        assert_eq!(replace_text(&regex, "none", "x", true).1, 0);
    }

    #[test]
    fn replace_writes_files_and_unsaved_tabs() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("a.php"), "old\r\nold\r\n")?;
        fs::write(root.join("b.php"), "old\n")?;
        fs::write(root.join("c.txt"), "old\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some())
        {
            assert!(Instant::now() < deadline);
            editor.poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        editor.open_tab(Path::new("b.php"));
        let tab = editor.active.unwrap();
        editor.tabs[tab].text = "old old\n".into();
        editor.search.query = "old".into();
        editor.search.masks = "*.php".into();
        editor.search.replace = Some("new".into());
        editor.replace_in_project(&ctx);
        assert_eq!(fs::read_to_string(root.join("a.php"))?, "new\r\nnew\r\n");
        assert_eq!(fs::read_to_string(root.join("b.php"))?, "old\n");
        assert_eq!(editor.tabs[tab].text, "new new\n");
        assert_eq!(fs::read_to_string(root.join("c.txt"))?, "old\n");
        assert_eq!(editor.status, "Replaced 4 occurrences in 2 files");
        Ok(())
    }

    #[test]
    fn background_search_stops_at_the_limit() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("many.txt"), "x\n".repeat(LIMIT + 50))?;
        let search = start(
            temp.path().to_path_buf(),
            vec![PathBuf::from("many.txt")],
            HashMap::new(),
            pattern("x", Options::default()).unwrap(),
            Vec::new(),
            Context::default(),
        );
        let (hits, truncated) = run(&search);
        assert!(truncated);
        assert_eq!(hits.len(), LIMIT + 1);
        Ok(())
    }

    #[test]
    fn masks_with_many_stars_finish_quickly() {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let name = format!("{}.txt", "a".repeat(64));
            let found = matches_mask(&masks("*a*a*a*a*a*a*a*a*a*a*a*a*b"), Path::new(&name));
            let _ = done.send(found);
        });
        let found = finished.recv_timeout(Duration::from_secs(2));
        assert_eq!(found, Ok(false), "the mask took longer than 2 s");
    }

    fn open_indexed(root: &Path, ctx: &Context) -> App {
        let mut editor = App::new(ctx, None);
        editor.recent_path = None;
        editor.open_project(root, ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some())
        {
            assert!(Instant::now() < deadline);
            editor.poll(ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        editor
    }

    #[test]
    fn replace_reports_files_in_unknown_encodings() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("a.php"), "old\n")?;
        // Windows-1250 has no character for the last byte.
        let latin = b"old \x81\n";
        fs::write(root.join("latin.php"), latin)?;
        let ctx = Context::default();
        let mut editor = open_indexed(root, &ctx);
        editor.search.query = "old".into();
        editor.search.replace = Some("new".into());
        editor.replace_in_project(&ctx);
        assert_eq!(fs::read_to_string(root.join("a.php"))?, "new\n");
        assert_eq!(fs::read(root.join("latin.php"))?, latin);
        assert!(
            editor.status.contains("latin.php"),
            "the skipped file is not reported: {}",
            editor.status
        );
        assert_eq!(
            editor.status,
            "Replaced 1 occurrence in 1 file; skipped: latin.php (unknown encoding)"
        );
        Ok(())
    }

    #[test]
    fn replace_keeps_the_encoding_of_each_file() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let windows = b"old \xb9\x9c\r\n";
        fs::write(root.join("a.txt"), windows)?;
        fs::write(root.join("b.txt"), windows)?;
        let ctx = Context::default();
        let mut editor = open_indexed(root, &ctx);
        editor.search.query = "OLD ą".into();
        editor.search.replace = Some("new ż".into());
        editor.replace_in_project(&ctx);
        assert_eq!(fs::read(root.join("a.txt"))?, b"new \xbf\x9c\r\n");

        editor.search.query = "new".into();
        editor.search.replace = Some("🦀".into());
        editor.replace_in_project(&ctx);
        assert_eq!(fs::read(root.join("b.txt"))?, b"new \xbf\x9c\r\n");
        assert!(editor.status.contains("“🦀”"), "{}", editor.status);
        Ok(())
    }

    #[test]
    fn files_too_large_to_edit_are_searched_and_replaced_in() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let filler = "line\n".repeat(200_000);
        fs::write(root.join("big.log"), format!("{filler}needle\n"))?;
        let ctx = Context::default();
        let mut editor = open_indexed(root, &ctx);
        // The open tab has no text to search in.
        editor.open_tab(Path::new("big.log"));
        assert!(!editor.tabs[0].editable());
        editor.search.open = true;
        editor.search.kind = Kind::Code;
        editor.search.query = "needle".into();
        editor.restart_search(&ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor.search.running.is_some() {
            assert!(Instant::now() < deadline, "the search did not finish");
            editor.poll_search();
            std::thread::sleep(Duration::from_millis(2));
        }
        let lines: Vec<_> = editor
            .search
            .hits
            .iter()
            .map(|hit| hit.position.line)
            .collect();
        assert_eq!(lines, [200_000]);
        editor.search.replace = Some("thread".into());
        editor.replace_in_project(&ctx);
        assert_eq!(
            fs::read_to_string(root.join("big.log"))?,
            format!("{filler}thread\n")
        );
        Ok(())
    }

    /// The recursive matcher the linear one replaced, as the reference for small inputs.
    fn reference_glob(mask: &[char], text: &[char]) -> bool {
        match mask.split_first() {
            None => text.is_empty(),
            Some(('*', rest)) => (0..=text.len()).any(|skip| reference_glob(rest, &text[skip..])),
            Some((&head, rest)) => text
                .split_first()
                .is_some_and(|(&c, tail)| (head == '?' || head == c) && reference_glob(rest, tail)),
        }
    }

    /// Every string up to `max` characters long over `alphabet`.
    fn strings(alphabet: &[char], max: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut last = vec![String::new()];
        for _ in 0..max {
            last = last
                .iter()
                .flat_map(|prefix| alphabet.iter().map(move |c| format!("{prefix}{c}")))
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    #[test]
    fn glob_agrees_with_the_recursive_matcher() {
        let texts = strings(&['a', 'b', 'ą'], 5);
        for mask in strings(&['a', 'b', '*', '?'], 5) {
            let mask_chars: Vec<char> = mask.chars().collect();
            for text in &texts {
                let text_chars: Vec<char> = text.chars().collect();
                assert_eq!(
                    glob(&mask, text),
                    reference_glob(&mask_chars, &text_chars),
                    "mask {mask:?} on {text:?}"
                );
            }
        }
    }

    #[test]
    fn search_reports_the_files_it_cannot_read() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("a.txt"), "needle\n")?;
        fs::write(root.join("latin.txt"), b"needle \x81\n")?;
        fs::write(root.join("big.txt"), "needle ".repeat(1_600_000))?;
        fs::write(root.join("image.png"), b"\x89PNG\0\0needle")?;
        let mut big_binary = vec![0_u8; usize::try_from(SEARCHED_FILE).unwrap() + 1];
        big_binary.extend_from_slice(b"needle");
        fs::write(root.join("big.bin"), big_binary)?;
        let files = ["a.txt", "latin.txt", "big.txt", "image.png", "big.bin"].map(PathBuf::from);
        let search = start(
            root.to_path_buf(),
            files.to_vec(),
            HashMap::new(),
            pattern("needle", Options::default()).unwrap(),
            Vec::new(),
            Context::default(),
        );
        let mut hits = 0;
        let skipped = loop {
            match search.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Hits(batch) => hits += batch.len(),
                Event::Done { skipped, .. } => break skipped,
            }
        };
        assert_eq!(hits, 1);
        assert_eq!(skipped.total, 2);
        assert_eq!(
            skipped.sample,
            [
                (PathBuf::from("latin.txt"), Skip::UnknownEncoding),
                (PathBuf::from("big.txt"), Skip::TooLarge),
            ]
        );
        let mut panel = Panel {
            query: "needle".into(),
            hits: Vec::new(),
            finished: Some((false, Duration::from_millis(3))),
            skipped,
            ..Panel::default()
        };
        assert_eq!(panel.status(false), "No results · skipped: 2 files");
        panel.skipped.sample.truncate(1);
        panel.skipped.total = 1;
        assert_eq!(
            skipped_list(&panel.skipped),
            "Skipped files:\nlatin.txt (unknown encoding)"
        );
        Ok(())
    }

    #[test]
    fn skipped_files_keep_an_exact_count_and_a_bounded_sample() {
        let mut skipped = Skipped::default();
        for n in 0..Skipped::SAMPLE + 30 {
            skipped.push(PathBuf::from(format!("f{n}")), Skip::UnknownEncoding);
        }
        assert_eq!(skipped.total, Skipped::SAMPLE + 30);
        assert_eq!(skipped.sample.len(), Skipped::SAMPLE);
        assert_eq!(skipped.sample[0].0, PathBuf::from("f0"));
        assert!(skipped_list(&skipped).ends_with("30 more"));
    }
}
