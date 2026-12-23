#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// Use the shared catalog with rust-i18n's default (unminified) keys.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
#[macro_use]
extern crate rust_i18n;

mod agent;
mod autosave;
mod blame;
use neruvik_editor::brackets;
mod carets;
mod chrome;
mod code_actions;
mod commit;
mod compare;
mod completion;
mod conflicts;
mod credentials;
mod database;
#[cfg(feature = "marketplace")]
mod marketplace;
use neruvik_editor::dataflow;
mod debugger;
mod diagnostics;
mod diff_view;
mod documentation;
mod drop;
mod editing;
mod elastic_workspace;
mod elasticsearch;
mod execution;
mod extension_host;
mod file_kind;
mod fixes;
mod folding;
mod foldview;
mod formatting;
mod git;
mod gitlab;
mod grammars;
mod guard;
mod gutter;
mod history;
mod http;
mod hunks;
mod i18n;
mod images;
mod inline_agent;
mod language;
mod make;
mod map;
mod map_graph;
mod merge;
mod native_plugins;
mod open_problem;
mod permission;
mod phpdoc;
mod plugin_ui;
mod preferences;
mod problems;
mod proposal;
mod pty;
mod qa;
mod recipes;
mod review;
mod runs;
mod runtime;
mod save;
mod search;
mod shelves;
mod shortcuts;
mod single;
mod specs;
mod suggest;
mod tasks;
mod testing;
use neruvik_editor::text_edit;
mod theme;
mod tools;
mod trace;
mod tree_actions;
mod tree_ops;
mod trust;
mod ui;
mod undo;
mod usage;
mod welcome;
mod workspace;
mod worktree;

use egui::{
    Color32, Context, FontId, Frame, Key, RichText, Stroke, TextFormat, Ui,
    text::{CCursor, CCursorRange, LayoutJob},
};
use execution::{AgentTurn, Attachment, Execution, Stream};
use language::{Client, Location, Range};
use neruvik::Project;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use syntect::{highlighting::ThemeSet, parsing::SyntaxSet, util::LinesWithEndings};
use theme::pal;
use workspace::{Job, JobEvent, JobResult, RunConfig, Session, Settings};

const MAX_FILE: u64 = 512 * 1024;
/// How many times quiet requests start a server again after it stopped on its own.
const MAX_RESTARTS: u32 = 3;

#[derive(Default)]
struct Tree {
    folders: BTreeMap<std::ffi::OsString, Tree>,
    files: BTreeMap<String, PathBuf>,
    /// Marked as left out of listings and search.
    excluded: bool,
    /// The system refused to list it.
    unreadable: bool,
    /// For an excluded directory: what is in it has been read.
    loaded: bool,
}

enum TreeAction {
    Open(PathBuf),
    Search(PathBuf),
    Menu(ui::tree_menu::MenuAction),
}

#[derive(Clone, Copy)]
struct TreeSelection<'a> {
    current: Option<&'a Path>,
    reveal: bool,
    atlas: Option<&'a egui::TextureHandle>,
    git: &'a git::Panel,
    shortcuts: &'a shortcuts::Registry,
}

impl Tree {
    fn insert(&mut self, path: &Path) {
        let mut node = self;
        if let Some(parent) = path.parent() {
            for part in parent.components() {
                node = node
                    .folders
                    .entry(part.as_os_str().to_os_string())
                    .or_default();
            }
        }
        node.files.insert(name(path), path.into());
    }

    /// Add a directory the files do not lead to: an empty one, or one left out of the listing.
    fn insert_dir(&mut self, directory: &neruvik::Directory) {
        let mut node = self;
        for part in directory.path.components() {
            node = node
                .folders
                .entry(part.as_os_str().to_os_string())
                .or_default();
        }
        node.excluded = directory.excluded;
        node.unreadable = directory.unreadable;
    }

    /// Add what was read inside the directory `directory`, and note that it has been read.
    fn insert_contents(&mut self, directory: &Path, scan: &neruvik::Scan) {
        for entry in &scan.directories {
            self.insert_dir(entry);
        }
        for file in &scan.files {
            self.insert(file);
        }
        let mut node = self;
        for part in directory.components() {
            node = node
                .folders
                .entry(part.as_os_str().to_os_string())
                .or_default();
        }
        node.loaded = true;
    }

    /// Update hidden descendants too, so reopening a collapsed root starts one level deep.
    fn set_expanded(&self, ui: &Ui, prefix: &Path, expanded: bool) {
        for (folder, children) in &self.folders {
            let path = prefix.join(folder);
            let id = ui.make_persistent_id(("folder", &path));
            ui.data_mut(|data| data.insert_temp(id, expanded));
            children.set_expanded(ui, &path, expanded);
        }
    }

    /// Draw the folders and files under `prefix` and return the action the user chose.
    /// Each row's rectangle goes to `targets` with its drop destination.
    fn show(
        &self,
        ui: &mut Ui,
        selection: TreeSelection<'_>,
        prefix: &Path,
        targets: &mut Vec<(egui::Rect, PathBuf)>,
        state: &mut ui::tree_menu::TreeState,
    ) -> Option<TreeAction> {
        let TreeSelection {
            atlas,
            git,
            shortcuts,
            ..
        } = selection;
        let mut selected = None;
        let depth = prefix.components().count();
        let visual = chrome::TreeStyle { atlas, depth };
        if state.new_entry_parent() == Some(prefix) {
            selected = state.draw_new_entry(ui, atlas, depth).or(selected);
        }
        for (folder, children) in &self.folders {
            let path = prefix.join(folder);
            let ancestor = selection
                .current
                .is_some_and(|active| active.starts_with(&path));
            let id = ui.make_persistent_id(("folder", &path));
            let mut expanded = ui
                .ctx()
                .data(|data| data.get_temp::<bool>(id))
                .unwrap_or(ancestor);
            let receives_entry = state.new_entry_parent() == Some(path.as_path());
            if (selection.reveal && ancestor) || receives_entry {
                expanded = true;
                ui.data_mut(|data| data.insert_temp(id, true));
            }
            state.apply_fold(ui, id, &path, &mut expanded);
            if state.is_renaming(&path) {
                selected = state.draw_rename(ui, atlas, depth, true).or(selected);
            } else {
                let look = chrome::RowLook {
                    cut: state.is_cut(&path),
                    excluded: children.excluded,
                    unreadable: children.unreadable,
                    picked: state.is_picked(&path),
                };
                let row = visual.folder(ui, id, &folder.to_string_lossy(), expanded, look);
                targets.push((row.rect, path.clone()));
                state.visible.push((path.clone(), true));
                state.pick_on_click(&path, &row.row);
                if let Some(action) =
                    ui::tree_menu::drag_and_drop(ui, &row.row, Some(&path), Some(&path))
                {
                    selected = Some(TreeAction::Menu(action));
                }
                let menu = ui::tree_menu::Target {
                    path: &path,
                    directory: true,
                    excluded: children.excluded,
                    can_paste: state.clipboard.is_some(),
                    shortcuts,
                };
                let mut chosen = None;
                row.row
                    .context_menu(|ui| chosen = ui::tree_menu::context_menu(ui, &menu));
                if let Some(action) = chosen {
                    selected = Some(TreeAction::Menu(action));
                }
                if row.search {
                    selected = Some(TreeAction::Search(path.clone()));
                }
                if row.toggle {
                    expanded = !expanded;
                    ui.ctx().data_mut(|data| data.insert_temp(id, expanded));
                }
            }
            if expanded && children.excluded && !children.loaded && !state.loading.contains(&path) {
                // What is in an excluded directory is read when it is opened.
                selected = selected.or(Some(TreeAction::Menu(
                    ui::tree_menu::MenuAction::LoadExcluded(path.clone()),
                )));
            }
            if expanded {
                state.open.insert(path.clone());
                selected = children
                    .show(ui, selection, &path, targets, state)
                    .or(selected);
            }
        }
        for (label, path) in &self.files {
            if state.is_renaming(path) {
                selected = state.draw_rename(ui, atlas, depth, false).or(selected);
                continue;
            }
            let active = selection.current == Some(path);
            let mark = git
                .status
                .as_ref()
                .and_then(|status| status.tree_mark(path));
            let look = chrome::RowLook {
                cut: state.is_cut(path),
                picked: state.is_picked(path),
                ..chrome::RowLook::default()
            };
            let row = visual.file_with(ui, path, label, active, mark, look);
            if selection.reveal && active {
                row.scroll_to_me(Some(egui::Align::Center));
            }
            targets.push((row.rect, prefix.to_path_buf()));
            state.visible.push((path.clone(), false));
            state.pick_on_click(path, &row);
            // Dropping beside the files of a directory puts the entry in that directory.
            if let Some(action) = ui::tree_menu::drag_and_drop(ui, &row, Some(path), Some(prefix)) {
                selected = Some(TreeAction::Menu(action));
            }
            let menu = ui::tree_menu::Target {
                path,
                directory: false,
                excluded: false,
                can_paste: state.clipboard.is_some(),
                shortcuts,
            };
            let mut chosen = None;
            row.context_menu(|ui| chosen = ui::tree_menu::context_menu(ui, &menu));
            if let Some(action) = chosen {
                selected = Some(TreeAction::Menu(action));
            } else if row.clicked() {
                selected = Some(TreeAction::Open(path.clone()));
            }
        }
        selected
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn file_badge(path: &Path) -> (&'static str, Color32) {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => ("rs", pal().amber),
        Some("php") => ("php", pal().purple),
        Some("go") => ("go", Color32::LIGHT_BLUE),
        Some("ts" | "tsx") => ("ts", Color32::LIGHT_BLUE),
        Some("js" | "jsx") => ("js", pal().amber),
        Some("vue" | "css" | "html") => ("web", pal().green),
        Some("json" | "toml" | "yaml" | "yml") => ("{}", pal().amber),
        Some("http") => ("api", pal().green),
        _ => ("·", pal().muted),
    }
}

/// What reading the project gives: the indexed files, the tree, the branch, and the contents
/// of the excluded directories that have been read.
type Indexed = (
    Vec<PathBuf>,
    Tree,
    Option<String>,
    BTreeMap<PathBuf, neruvik::Scan>,
);
type Indexing = Receiver<io::Result<Indexed>>;

#[derive(Clone, Copy)]
enum RunTarget {
    Configured(usize),
    ActiveFile,
}

struct Workspace {
    project: Project,
    /// Indexed paths in path-component order, as returned by `Project::find_files`.
    files: Vec<PathBuf>,
    tree: Tree,
    indexing: Option<Indexing>,
    branch: Option<String>,
    /// What is in the excluded directories that were opened or reloaded. A reading of the
    /// project that nothing asked for keeps it as it is: an excluded directory is not watched.
    excluded_contents: BTreeMap<PathBuf, neruvik::Scan>,
    settings: Settings,
    /// What the person allowed the agent in this project, kept outside the project.
    trust: trust::Project,
    /// The project has its own Claude settings, skipped until it is trusted.
    claude_settings: bool,
    plugins: Vec<neruvik_framework::Detected>,
    framework_probe: Option<Receiver<Vec<neruvik_framework::Detected>>>,
    restore_framework_run: Option<String>,
    runs: Vec<RunConfig>,
}
impl Workspace {
    fn root(&self) -> &Path {
        self.project.root()
    }

    /// Read the project again. The excluded directories keep what was read from them.
    fn refresh(&mut self, ctx: &Context) {
        self.refresh_reading(ctx, Vec::new());
    }

    /// Read the project again because the person asked for it: the excluded directories that
    /// were opened are read again too, and so is `also`, if it is inside one.
    fn refresh_forced(&mut self, ctx: &Context, also: Option<&Path>) {
        let mut again: Vec<PathBuf> = self.excluded_contents.keys().cloned().collect();
        if let Some(inside) = also
            && let Some(excluded) = self
                .settings
                .excluded_dirs
                .iter()
                .find(|directory| inside.starts_with(directory))
            && !again.contains(excluded)
        {
            again.push(excluded.clone());
        }
        self.refresh_reading(ctx, again);
    }

    fn refresh_reading(&mut self, ctx: &Context, again: Vec<PathBuf>) {
        let (sender, receiver) = mpsc::channel();
        let root = self.root().to_path_buf();
        let excluded = self.settings.excluded_dirs.clone();
        // What stays: the contents of directories that are still excluded.
        let mut kept = self.excluded_contents.clone();
        kept.retain(|directory, _| excluded.contains(directory));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = Project::open(&root).and_then(|project| {
                let scan = project.scan(&excluded)?;
                for directory in again
                    .iter()
                    .filter(|directory| excluded.contains(directory))
                {
                    // A directory that cannot be read now is left as it was.
                    if let Ok(contents) = project.scan_directory(directory) {
                        kept.insert(directory.clone(), contents);
                    }
                }
                let mut tree = Tree::default();
                for directory in &scan.directories {
                    tree.insert_dir(directory);
                }
                for file in &scan.files {
                    tree.insert(file);
                }
                for (directory, contents) in &kept {
                    tree.insert_contents(directory, contents);
                }
                Ok((scan.files, tree, workspace::git_branch(&root), kept))
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.indexing = Some(receiver);
    }
}

struct Document {
    relative: PathBuf,
    /// When the tab was last switched to, by [`App::view_clock`]: the oldest closes first
    /// once more tabs are open than the setting allows.
    viewed: u64,
    text: String,
    saved: String,
    disk: String,
    disk_generation: u64,
    changes: u64,
    /// What the editor on screen shows of it.
    view: ui::editor::ViewState,
    cached_position: Cell<Option<(u64, usize, language::Position)>>,
    cached_line_count: Cell<Option<(u64, usize)>>,
    pending_jump: Option<PendingJump>,
    formatted_cursor: Option<usize>,
    crlf: bool,
    undo: undo::Undo,
    auto_save: autosave::State,
    pending_save: Option<save::PendingSave>,
    pending_write: Option<save::PendingWrite>,
    server_edit_requires_save: bool,
}

struct PendingJump {
    range: std::ops::Range<usize>,
    revision: u64,
}

impl Document {
    /// LSP coordinates in the real document, before projecting folded lines.
    fn cursor_position(&self) -> language::Position {
        if let Some((revision, cursor, position)) = self.cached_position.get()
            && revision == self.changes
            && cursor == self.view.cursor
        {
            return position;
        }
        let position = language::position(&self.text, self.view.cursor);
        self.cached_position
            .set(Some((self.changes, self.view.cursor, position)));
        position
    }

    /// Moving the caret does not change the line count.
    fn line_count(&self) -> usize {
        if let Some((revision, count)) = self.cached_line_count.get()
            && revision == self.changes
        {
            return count;
        }
        let count = self.text.bytes().filter(|b| *b == b'\n').count() + 1;
        self.cached_line_count.set(Some((self.changes, count)));
        count
    }

    fn jump_to(&mut self, cursor: usize) {
        self.queue_jump(cursor..cursor);
    }

    fn queue_jump(&mut self, range: std::ops::Range<usize>) {
        self.pending_jump = Some(PendingJump {
            range,
            revision: self.changes,
        });
    }

    fn pending_destination(&self) -> Option<&std::ops::Range<usize>> {
        self.pending_jump
            .as_ref()
            .filter(|jump| jump.revision == self.changes)
            .map(|jump| &jump.range)
    }

    /// A file from outside the project, opened by dropping it on the window: it stays
    /// out of the session and gets no language server.
    fn external(&self) -> bool {
        self.relative.is_absolute()
    }

    fn dirty(&self) -> bool {
        self.text != self.saved
    }

    fn saving(&self) -> bool {
        self.pending_write.is_some()
    }

    fn on_disk(&self, text: &str) -> String {
        with_line_endings(text, self.crlf)
    }

    /// Update the editor and its disk snapshot after a successful reload or edit.
    fn set_disk_text(&mut self, text: String, crlf: bool, disk: String) {
        if let Some(jump) = self
            .pending_jump
            .as_mut()
            .filter(|jump| jump.revision == self.changes && self.text == text)
        {
            jump.revision += 1;
        }
        self.text.clone_from(&text);
        self.set_disk_baseline(text, crlf, disk);
        self.server_edit_requires_save = false;
        self.changes += 1;
        self.formatted_cursor = None;
        self.view.highlight = None;
    }

    fn set_disk_baseline(&mut self, text: String, crlf: bool, disk: String) {
        self.saved = text;
        self.disk = disk;
        self.disk_generation += 1;
        self.crlf = crlf;
    }

    fn reload(&mut self, path: &Path) -> io::Result<()> {
        if let Some(write) = &mut self.pending_write {
            write.reload_revision = Some(self.changes);
            return Ok(());
        }
        let disk = fs::read_to_string(path)?;
        let (text, crlf) = split_line_endings(disk.clone());
        self.set_disk_text(text, crlf, disk);
        Ok(())
    }
}

/// Send the unsaved text of the other project tabs that `key`'s server handles, so it
/// answers project-wide questions from what is on screen. `custom` is the project's
/// settings when it configures its own servers.
/// Whether a server in this state can be asked for folding ranges: one that is not told
/// about edits (`sync_kind` 0) would answer for the text it last saw.
fn reports_folding_with(ready: bool, capabilities: &Value, sync_kind: u64) -> bool {
    ready
        && sync_kind != 0
        && !matches!(
            capabilities["foldingRangeProvider"],
            Value::Null | Value::Bool(false)
        )
}

fn sync_others(
    client: &mut Client,
    tabs: &[Document],
    current: &Document,
    root: &Path,
    key: &str,
    custom: Option<&Settings>,
) -> io::Result<()> {
    let others = tabs
        .iter()
        .filter(|other| other.dirty() && !other.external() && other.relative != current.relative);
    for other in others {
        let Some((language, command)) = language::server(&other.relative) else {
            continue;
        };
        let same =
            if custom.is_some_and(|settings| settings.language_servers.contains_key(language)) {
                language == key
            } else {
                command[0] == key
            };
        if same {
            client.sync(&root.join(&other.relative), language, &other.text)?;
        }
    }
    Ok(())
}

/// `text` as it goes to disk: with `crlf`, every line ends in `\r\n`, including lines
/// that already had one, such as text pasted from elsewhere.
fn with_line_endings(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

fn read_text(path: &Path) -> io::Result<(String, bool)> {
    Ok(split_line_endings(fs::read_to_string(path)?))
}

/// Text as read from disk, with `\r\n` turned into `\n` when every line ends that
/// way, and whether it did.
fn split_line_endings(text: String) -> (String, bool) {
    let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
    if crlf {
        (text.replace("\r\n", "\n"), true)
    } else {
        (text, false)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Sidebar {
    Project,
    Git,
    Specs,
    Plugins,
    Scratches,
    Reviews,
    Databases,
}
#[derive(Clone, Copy, PartialEq)]
enum Dock {
    History,
    Branches,
    Usages,
    Problems,
    Elasticsearch,
    Http,
    Sql,
    Make,
    Tests,
    Debug,
    Process(Stream),
}
#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Complete,
    References,
    Definition,
    Implementation,
    Hover,
    CallHierarchy,
    Rename,
    /// Quick fixes and refactorings at the cursor (Ctrl+.).
    CodeActions,
    Format,
    /// The blocks of the file that can fold, asked for in the background.
    FoldingRange,
}

impl Operation {
    fn needs_unsaved_tabs(self) -> bool {
        matches!(
            self,
            Self::References | Self::Definition | Self::Implementation | Self::Rename
        )
    }
}

struct Request {
    id: u64,
    /// The key of the server that was asked, as in `App::clients`.
    server: String,
    operation: Operation,
    path: PathBuf,
    changes: u64,
    cursor: usize,
    sent: Instant,
}

/// A request held until its server answers initialize.
struct Waiting {
    /// The key of the server, as in `App::clients`.
    server: String,
    operation: Operation,
    /// Asked without the user, so it does not reset the server's crash count.
    quiet: bool,
}

/// Closing the window or a group of file tabs.
#[derive(PartialEq, Eq)]
enum Closing {
    No,
    /// Complete a close request after in-flight writes finish.
    AfterSave,
    /// The window asks whether to close without saving.
    Asking,
    /// Only discard the files and revisions the user was asked about.
    Files {
        start: usize,
        revisions: Vec<(PathBuf, u64)>,
    },
    /// The user chose to close without saving.
    Allowed,
}

/// Code completion: the suggestions shown, the selected one, and typing that asks for
/// them after a pause.
struct Completion {
    items: Vec<completion::Item>,
    index: usize,
    /// The server that sent the items, to ask it about one of them.
    server: String,
    documented: Option<completion::Documented>,
    /// Scroll the list to the selected item on the next frame.
    scroll_to_selection: bool,
    /// Ask for suggestions once typing pauses.
    auto: bool,
    last_edit: Instant,
}

impl Default for Completion {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            index: 0,
            server: String::new(),
            documented: None,
            scroll_to_selection: false,
            auto: false,
            last_edit: Instant::now(),
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "the root of the UI state: each flag is a panel's visibility or a one-frame request"
)]
struct App {
    palette: ui::Palette,
    /// Find in file, Go to line (Ctrl+G), Rename (F2) and New scratch.
    find: ui::LineDialog,
    goto: ui::LineDialog,
    rename: ui::LineDialog,
    scratch: ui::LineDialog,
    completion: Completion,
    shell: pty::Shell,
    /// The agent's tokens and cost today in the open project.
    usage_today: usage::Usage,
    recipe_library: recipes::Library,
    workspace: Option<Workspace>,
    tabs: Vec<Document>,
    save_writer: save::Writer,
    active: Option<usize>,
    /// Counts the switches to a tab, to tell which one was looked at longest ago.
    view_clock: u64,
    recent: Vec<PathBuf>,
    recent_path: Option<PathBuf>,
    logo: Option<egui::TextureHandle>,
    icon_atlas: Option<egui::TextureHandle>,
    sidebar: Sidebar,
    sidebar_open: bool,
    dock: Option<Dock>,
    last_dock: Dock,
    dock_max: bool,
    /// The name sent with the pending rename request.
    rename_to: String,
    /// Places left by jumps, for ⌘/Ctrl+[ and ⌘/Ctrl+].
    back: Vec<(PathBuf, usize)>,
    forward: Vec<(PathBuf, usize)>,
    agent: bool,
    prompt: String,
    agent_turns: Vec<AgentTurn>,
    agent_activity: bool,
    attachment: Option<Attachment>,
    /// Pictures attached to the next message, and those on their way to the agent.
    agent_images: Vec<images::Image>,
    outgoing_images: Vec<images::Image>,
    /// Messages written while the agent was busy, sent one by one when it is free.
    agent_queue: Vec<agent::Queued>,
    /// Stopping the agent holds the queue until the person resumes it.
    queue_paused: bool,
    /// The agent's permission question on screen.
    permission: Option<permission::Ask>,
    /// Tasks working side by side in their own worktrees.
    tasks: tasks::Board,
    /// The language server's quick fixes on offer.
    code_actions: code_actions::CodeActions,
    /// The agent rewriting a fragment in the editor (Ctrl+I).
    inline: inline_agent::Inline,
    /// Code suggested while typing, shown after the caret.
    suggest: suggest::Suggest,
    /// The project's tests and their last results.
    tests: testing::Explorer,
    /// The conflicted file being resolved.
    conflict: Option<conflicts::View>,
    /// Breakpoints and the debugging session.
    debugger: debugger::Debugger,
    agent_job: Option<Job>,
    task: usize,
    environment: String,
    execution: Execution,
    command_line: String,
    command_history: execution::History,
    make: Option<Vec<make::Target>>,
    preferences: preferences::Preferences,
    preferences_path: Option<PathBuf>,
    preferences_open: bool,
    preferences_page: preferences::Page,
    preferences_search: String,
    shelves_open: bool,
    shelves: Vec<shelves::Stored>,
    shelf_name: String,
    window_changed: Option<Instant>,
    agent_mode: agent::Mode,
    agent_session: u32,
    /// CLI session per conversation and engine, resumed by the next message.
    agent_threads: HashMap<(u32, agent::Engine), String>,
    /// Snapshot taken before an Execute run, and the result to review after it.
    work_before: Option<String>,
    /// Git blame in the editor's gutter.
    blame: blame::State,
    work: Option<agent::Work>,
    /// A git step for the agent's work running on a worker thread.
    work_job: Option<Receiver<agent::WorkJob>>,
    agent_chips: Vec<agent::Chip>,
    proposal: Option<proposal::Proposal>,
    proposal_open: bool,
    proposal_stale: Vec<PathBuf>,
    proposal_checked: Option<Instant>,
    trace: trace::Trace,
    http: http::Panel,
    http_host: neruvik_plugin_host::Host,
    framework_host: neruvik_plugin_host::Host,
    reviews: review::Panel,
    db: database::Panel,
    runtimes: HashMap<&'static str, Option<String>>,
    runtime_jobs: Vec<Receiver<(&'static str, Option<String>)>>,
    tools: Vec<tools::Tool>,
    tool: Option<tools::Tool>,
    tool_rect: Option<egui::Rect>,
    commit_view: Option<commit::View>,
    status: String,
    clients: HashMap<String, Client>,
    failed_servers: HashSet<String>,
    /// How many times each server stopped on its own since the project opened; quiet
    /// requests restart it up to [`MAX_RESTARTS`] times.
    server_crashes: HashMap<String, u32>,
    requests: Vec<Request>,
    /// A request waiting for its server to finish starting.
    queued: Option<Waiting>,
    next_id: u64,
    usages: Vec<Location>,
    references: Option<ui::references::Peek>,
    diagnostics: diagnostics::LanguageServers,
    extensions: extension_host::Extensions,
    /// The documentation the last hover request brought.
    hover: Option<Vec<documentation::Part>>,
    markdown: egui_commonmark::CommonMarkCache,
    focus_editor: bool,
    custom_lsp: bool,
    syntax: SyntaxSet,
    themes: ThemeSet,
    closing: Closing,
    search: search::Panel,
    run_editor: Option<runs::Editor>,
    shift_tap: Option<Instant>,
    shift_down: bool,
    /// The carets of the active editor while there are several, and their gestures.
    carets: carets::Carets,
    elastic: elasticsearch::Panel,
    elastic_host: neruvik_plugin_host::Host,
    #[cfg(feature = "marketplace")]
    marketplace: marketplace::Marketplace,
    elastic_workspace: elastic_workspace::Panel,
    git: git::Panel,
    compare: Option<compare::Compare>,
    welcome: welcome::Screen,
    /// A file opened on its own, outside any project.
    single: Option<single::File>,
    /// Where files dragged onto the window can land.
    drops: drop::Drops,
    tree_state: ui::tree_menu::TreeState,
    /// The registered keyboard shortcuts, asked for the focused part of the window first.
    shortcut_registry: shortcuts::Registry,
    /// The part of the window the keyboard belongs to.
    focus: shortcuts::Focus,
    /// The editor had the keyboard last frame; a change to having it moves the focus there.
    editor_was_focused: bool,
    /// The change to the disk that a tree operation is making on a worker thread.
    tree_job: Option<tree_actions::Job>,
    /// The file the person last asked for that could not be opened, shown in place of the editor.
    open_problem: Option<open_problem::OpenProblem>,
    /// Why the last `load_tab` failed, for `open_tab` to show.
    last_problem: Option<open_problem::OpenProblem>,
    fix: Option<agent::FixLoop>,
    views: agent::Views,
    specs: specs::Panel,
    engine_label: String,
    /// Whether opening files may start language servers; QA runs turn them off so the
    /// result does not depend on what is installed on the machine.
    language_servers: bool,
}

/// What the status bar says about a language server's error reply.
fn server_error(error: &Value) -> String {
    error["message"]
        .as_str()
        .map_or_else(|| t!("app.status.server_error").into_owned(), str::to_owned)
}

impl App {
    fn new(ctx: &Context, initial: Option<PathBuf>) -> Self {
        Self::with_preferences_path(ctx, initial, preferences::path())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one line for each field of the application state"
    )]
    fn with_preferences_path(
        ctx: &Context,
        initial: Option<PathBuf>,
        preferences_path: Option<PathBuf>,
    ) -> Self {
        let recent_path = workspace::recent_path();
        let preferences = preferences::Preferences::load(preferences_path.as_deref());
        let elastic_host = native_plugins::bundled(
            neruvik_plugin_host::BundledPlugin::elastic(),
            preferences.elasticsearch_enabled,
        );
        #[cfg(feature = "marketplace")]
        let marketplace = marketplace::Marketplace::new(
            if cfg!(test) {
                None
            } else {
                preferences_path.as_deref()
            },
            ctx,
        );
        let mut app = Self {
            palette: ui::Palette::default(),
            find: ui::LineDialog::default(),
            goto: ui::LineDialog::default(),
            rename: ui::LineDialog::default(),
            scratch: ui::LineDialog::with_text("scratch.rs"),
            completion: Completion::default(),
            shell: pty::Shell::default(),
            usage_today: usage::Usage::default(),
            recipe_library: recipes::Library::default(),
            workspace: None,
            tabs: Vec::new(),
            save_writer: save::Writer::default(),
            active: None,
            recent: read_recent(recent_path.as_deref()),
            recent_path,
            logo: texture(ctx, "neruvik-logo", include_bytes!("../assets/neruvik.png")),
            icon_atlas: texture(ctx, "neruvik-icons", include_bytes!("../assets/icons.png")),
            sidebar: Sidebar::Project,
            sidebar_open: true,
            dock: None,
            last_dock: Dock::Process(Stream::Terminal),
            dock_max: false,
            rename_to: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
            agent: true,
            prompt: String::new(),
            agent_turns: Vec::new(),
            agent_activity: false,
            attachment: None,
            agent_images: Vec::new(),
            outgoing_images: Vec::new(),
            agent_queue: Vec::new(),
            queue_paused: false,
            permission: None,
            tasks: tasks::Board::default(),
            code_actions: code_actions::CodeActions::default(),
            inline: inline_agent::Inline::default(),
            suggest: suggest::Suggest::default(),
            tests: testing::Explorer::default(),
            conflict: None,
            debugger: debugger::Debugger::default(),
            agent_job: None,
            task: 0,
            environment: String::new(),
            execution: Execution::default(),
            command_line: String::new(),
            command_history: execution::History::default(),
            make: None,
            preferences,
            preferences_path,
            preferences_open: false,
            preferences_page: preferences::Page::default(),
            preferences_search: String::new(),
            shelves_open: false,
            shelves: Vec::new(),
            shelf_name: String::new(),
            window_changed: None,
            agent_mode: agent::Mode::default(),
            agent_session: 0,
            agent_threads: HashMap::new(),
            work_before: None,
            blame: blame::State::default(),
            work: None,
            work_job: None,
            agent_chips: Vec::new(),
            proposal: None,
            proposal_open: false,
            proposal_stale: Vec::new(),
            proposal_checked: None,
            trace: trace::Trace::default(),
            http: http::Panel::default(),
            http_host: http::transport_host(),
            framework_host: workspace::framework_host(),
            reviews: review::Panel::default(),
            db: database::Panel::default(),
            runtimes: HashMap::new(),
            runtime_jobs: Vec::new(),
            tools: Vec::new(),
            tool: None,
            tool_rect: None,
            commit_view: None,
            status: String::new(),
            clients: HashMap::new(),
            failed_servers: HashSet::new(),
            server_crashes: HashMap::new(),
            requests: Vec::new(),
            queued: None,
            next_id: 1,
            usages: Vec::new(),
            references: None,
            diagnostics: diagnostics::LanguageServers::default(),
            extensions: extension_host::Extensions::default(),
            hover: None,
            markdown: egui_commonmark::CommonMarkCache::default(),
            focus_editor: false,
            custom_lsp: false,
            syntax: SyntaxSet::load_defaults_newlines(),
            themes: ThemeSet::load_defaults(),
            closing: Closing::No,
            view_clock: 0,
            search: search::Panel::default(),
            run_editor: None,
            shift_tap: None,
            shift_down: false,
            carets: carets::Carets::default(),
            elastic: elasticsearch::Panel::default(),
            elastic_host,
            #[cfg(feature = "marketplace")]
            marketplace,
            elastic_workspace: elastic_workspace::Panel::default(),
            git: git::Panel::default(),
            compare: None,
            welcome: welcome::Screen::default(),
            single: None,
            drops: drop::Drops::default(),
            tree_state: ui::tree_menu::TreeState::default(),
            shortcut_registry: shortcuts::Registry::with_tree_shortcuts(cfg!(target_os = "macos")),
            focus: shortcuts::Focus::default(),
            editor_was_focused: false,
            tree_job: None,
            open_problem: None,
            last_problem: None,
            fix: None,
            views: agent::Views::default(),
            specs: specs::Panel::new(),
            engine_label: String::new(),
            language_servers: true,
        };
        if let Some(path) = initial {
            app.open_argument(&path, ctx);
        }
        app
    }

    /// Open what Neruvik was started with: a folder as a project, a file on its own.
    fn open_argument(&mut self, path: &Path, ctx: &Context) {
        if path.is_dir() {
            self.open_project(path, ctx);
        } else {
            self.open_single(path);
        }
    }

    fn poll_frameworks(&mut self) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(probe) = &workspace.framework_probe else {
            return;
        };
        let found = match probe.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Disconnected) => Vec::new(),
            Err(TryRecvError::Empty) => return,
        };
        workspace.framework_probe = None;
        let selected = workspace.restore_framework_run.take().or_else(|| {
            workspace
                .runs
                .get(self.task)
                .map(|config| config.name.clone())
        });
        workspace.plugins = found;
        workspace.runs =
            runs::configurations(workspace.root(), &workspace.plugins, &workspace.settings);
        self.task = selected
            .and_then(|name| workspace.runs.iter().position(|config| config.name == name))
            .unwrap_or(0);
    }

    fn reset_project(&mut self) {
        if matches!(self.closing, Closing::Files { .. }) {
            self.closing = Closing::No;
        }
        self.recipe_library = recipes::Library::default();
        self.tabs.clear();
        self.active = None;
        self.clients.clear();
        #[cfg(feature = "marketplace")]
        self.reset_marketplace_project();
        self.extensions = extension_host::Extensions::default();
        self.failed_servers.clear();
        self.server_crashes.clear();
        self.custom_lsp = false;
        self.requests.clear();
        self.queued = None;
        self.diagnostics.clear();
        self.usages.clear();
        self.references = None;
        self.completion = Completion::default();
        self.execution = Execution::default();
        self.agent_job = None;
        self.command_line.clear();
        self.command_history = execution::History::default();
        self.shell.terminal = None;
        self.shell.error = None;
        self.prompt.clear();
        self.agent_turns.clear();
        self.agent_threads.clear();
        self.work_before = None;
        self.work = None;
        self.agent_activity = false;
        self.attachment = None;
        self.task = 0;
        self.search = search::Panel::default();
        self.run_editor = None;
        self.elastic_host.close_project();
        self.elastic = elasticsearch::Panel::default();
        self.elastic_workspace = elastic_workspace::Panel::default();
        self.git = git::Panel::default();
        self.fix = None;
        self.views = agent::Views::default();
        self.specs = specs::Panel::new();
        self.reviews = review::Panel::default();
        self.http_host.close_project();
        self.framework_host.close_project();
        self.http = http::Panel::default();
        self.db.reset();
        self.trace = trace::Trace::default();
        self.proposal = None;
        self.proposal_open = false;
        self.commit_view = None;
        self.prune_tools();
    }

    fn close_project(&mut self) {
        if self.workspace.is_none() {
            return;
        }
        if self.tabs.iter().any(Document::saving) {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if self.tabs.iter().any(Document::dirty) {
            self.status = t!("app.status.save_before_close").into_owned();
            return;
        }
        self.persist_session();
        self.reset_project();
        self.workspace = None;
        self.dock = None;
        self.palette.open = false;
        self.status.clear();
        self.welcome = welcome::Screen::default();
    }

    fn open_single_recent(&mut self, ctx: &Context) {
        if let [only] = self.recent.as_slice()
            && only.is_dir()
        {
            let path = only.clone();
            self.open_project(&path, ctx);
        }
    }

    fn configure_optional_integrations(&mut self, settings: &Settings) {
        let disabled = &settings.disabled_plugins;
        self.http_host.set_enabled(
            !disabled
                .iter()
                .any(|id| id == neruvik_http::transport::PLUGIN_ID),
        );
        for kind in neruvik_database::Kind::ENGINES {
            self.db.enable_engine(
                kind,
                database::plugin::enabled(kind)
                    && !disabled.iter().any(|id| id == kind.plugin_id()),
            );
        }
    }

    fn start_framework_discovery(
        &self,
        root: &Path,
        ctx: &Context,
    ) -> Receiver<Vec<neruvik_framework::Detected>> {
        let (sender, receiver) = mpsc::channel();
        let client = self.framework_host.client();
        let (probe_root, repaint) = (root.to_path_buf(), ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(workspace::discover_frameworks(&client, &probe_root));
            repaint.request_repaint();
        });
        receiver
    }

    fn open_project(&mut self, path: &Path, ctx: &Context) {
        if self.saving_files() {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if self.tabs.iter().any(Document::dirty) {
            self.status = t!("app.status.save_before_switch").into_owned();
            return;
        }
        if self.tasks.running() > 0 {
            self.status = t!("app.status.tasks_running").into_owned();
            return;
        }
        self.make = None;
        self.http.collection = None;
        self.runtimes.clear();
        let result = (|| -> io::Result<_> {
            let project = Project::open(path)?;
            let moved = project
                .moved_legacy_folder()
                .then(|| worktree::reattach_moved(project.root()));
            let settings_path = project.root().join(".neruvik/config.json");
            let settings: Settings = workspace::read_json(&settings_path)?;
            if !settings_path.exists() {
                workspace::write_json(&settings_path, &settings)?;
            }
            let session: Session =
                workspace::read_json(&project.root().join(".neruvik/session.json"))?;
            Ok((project, settings, session, moved))
        })();
        let (project, settings, session, moved) = match result {
            Ok(project) => project,
            Err(error) => {
                self.status = t!("app.status.open_failed", error = error).into_owned();
                return;
            }
        };
        self.reset_project();
        self.configure_optional_integrations(&settings);
        self.dock = Some(Dock::Process(Stream::Terminal));
        self.status = match moved {
            None => String::new(),
            Some(Ok(())) => t!("app.status.kern_moved").into_owned(),
            Some(Err(error)) => t!("app.status.kern_moved_tasks", error = error).into_owned(),
        };
        let root = project.root().to_path_buf();
        self.usage_today = usage::load_today(&root);
        self.tasks = tasks::Board::load(&root);
        self.tests = testing::Explorer::default();
        let framework_probe = self.start_framework_discovery(&root, ctx);
        self.extensions = extension_host::Extensions::load(&root);
        let runs = runs::configurations(&root, &[], &settings);
        let trust = trust::load(trust::path().as_deref(), &root);
        let mut opened = Workspace {
            project,
            settings,
            trust,
            claude_settings: trust::has_claude_settings(&root),
            plugins: Vec::new(),
            framework_probe: Some(framework_probe),
            restore_framework_run: session.run.clone(),
            runs,
            files: Vec::new(),
            tree: Tree::default(),
            indexing: None,
            branch: None,
            excluded_contents: BTreeMap::new(),
        };
        elasticsearch::restore_ca_files(&mut opened.settings, &opened.trust);
        opened.refresh(ctx);
        self.engine_label = agent::choose(&opened.settings.agent).map_or_else(
            |_| t!("app.agent.none").into_owned(),
            |engine| engine.name().into(),
        );
        let environments = opened.settings.environment_names();
        self.environment = session
            .environment
            .clone()
            .filter(|name| environments.contains(name))
            .unwrap_or_else(|| environments[0].clone());
        self.http.choices.clone_from(&session.http_environments);
        self.task = session
            .run
            .as_ref()
            .and_then(|name| opened.runs.iter().position(|config| &config.name == name))
            .unwrap_or(0);
        self.workspace = Some(opened);
        self.load_map();
        self.command_history = execution::History::from_entries(session.terminal_history);
        // Every file that did not open is reported, after what opening the project said.
        let notice = std::mem::take(&mut self.status);
        let mut failed = Vec::new();
        for path in session.tabs {
            if !self.load_tab(&path) {
                failed.push(std::mem::take(&mut self.status));
            }
        }
        self.status = [notice, failed.join("; ")]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(path) = session.active {
            self.active = self
                .tabs
                .iter()
                .position(|tab| tab.relative == path)
                .or(self.active);
            if let Some(index) = self.active {
                self.view_clock += 1;
                self.tabs[index].viewed = self.view_clock;
            }
        }
        // A project in a temporary folder is not worth coming back to: one already in the
        // list goes, and this one is not added.
        self.recent.retain(|p| p != &root);
        if !is_temporary(&root, &std::env::temp_dir()) {
            self.recent.insert(0, root);
            self.recent.truncate(20);
        }
        self.save_recent();
    }

    fn persist_session(&mut self) {
        if let Some(workspace) = &self.workspace {
            let session = Session {
                tabs: self
                    .tabs
                    .iter()
                    .filter(|tab| !tab.external())
                    .map(|tab| tab.relative.clone())
                    .collect(),
                active: self
                    .active
                    .map(|index| &self.tabs[index])
                    .filter(|tab| !tab.external())
                    .map(|tab| tab.relative.clone()),
                environment: Some(self.environment.clone()),
                http_environments: self.http.choices.clone(),
                run: workspace
                    .runs
                    .get(self.task)
                    .map(|config| config.name.clone()),
                terminal_history: self.command_history.entries().to_vec(),
            };
            if let Err(error) =
                workspace::write_json(&workspace.root().join(".neruvik/session.json"), &session)
            {
                self.status = format!("Zapis sesji: {error}");
            }
        }
    }

    fn variables(&self) -> BTreeMap<String, String> {
        self.workspace
            .as_ref()
            .map_or_default(|workspace| workspace.settings.variables(&self.environment))
    }

    fn run_task(&mut self, ctx: &Context) {
        self.launch_config(RunTarget::Configured(self.task), ctx);
    }

    fn launch_config(&mut self, target: RunTarget, ctx: &Context) {
        if self.execution.active.is_some() {
            return;
        }
        let Some(workspace) = &self.workspace else {
            return;
        };
        let script;
        let config = match target {
            RunTarget::Configured(index) => {
                let Some(config) = workspace.runs.get(index) else {
                    return;
                };
                config
            }
            RunTarget::ActiveFile => {
                let Some(config) = self
                    .active
                    .and_then(|i| self.tabs.get(i))
                    .filter(|tab| !tab.dirty() && !tab.saving())
                    .and_then(|tab| runs::script(&tab.relative))
                else {
                    return;
                };
                script = config;
                &script
            }
        };
        match runs::launch(workspace.root(), config, &self.variables(), ctx) {
            Ok(job) => {
                self.execution.start(Stream::Output, job, &config.name);
                self.dock = Some(Dock::Process(Stream::Output));
            }
            Err(error) => self.status = format!("{}: {error}", config.name),
        }
    }

    fn run_make(&mut self, target: &str, ctx: &Context) {
        if self.execution.active.is_some() {
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let config = RunConfig {
            name: format!("make {target}"),
            program: "make".into(),
            args: runs::quote(target),
            directory: ".".into(),
            ..RunConfig::default()
        };
        match runs::launch(&root, &config, &self.variables(), ctx) {
            Ok(job) => {
                self.execution.start(Stream::Output, job, "");
                self.dock = Some(Dock::Process(Stream::Output));
            }
            Err(error) => self.status = format!("make {target}: {error}"),
        }
    }

    fn load_tab(&mut self, path: &Path) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        let mut seen_size = None;
        let result = (|| -> io::Result<_> {
            let full = dunce::canonicalize(workspace.root().join(path))?;
            // An absolute path from outside the project opens as an external tab; a
            // project path that leads outside it (`..`, a symlink) is refused.
            let relative = match full.strip_prefix(workspace.root()) {
                Ok(relative) => relative.to_path_buf(),
                Err(_) if path.is_absolute() => full.clone(),
                Err(_) => return Err(io::Error::other(t!("app.error.outside_project"))),
            };
            if let Some(index) = self.tabs.iter().position(|tab| tab.relative == relative) {
                return Ok(index);
            }
            let metadata = full.metadata()?;
            seen_size = Some(metadata.len());
            if let Some(kind) = open_problem::Kind::by_name(&full) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, kind));
            }
            if !metadata.is_file() {
                return Err(io::Error::other(t!("single.error.too_large")));
            }
            if metadata.len() > MAX_FILE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    open_problem::Kind::TooLarge,
                ));
            }
            let bytes = fs::read(&full)?;
            let disk = String::from_utf8(bytes).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    open_problem::Kind::of_bytes(error.as_bytes()),
                )
            })?;
            let (text, crlf) = split_line_endings(disk.clone());
            if text.contains('\0') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    open_problem::Kind::Binary,
                ));
            }
            let index = self.tabs.len();
            self.tabs.push(Document {
                relative,
                viewed: 0,
                text: text.clone(),
                saved: text,
                disk,
                disk_generation: 0,
                changes: 0,
                view: ui::editor::ViewState::default(),
                cached_position: Cell::default(),
                cached_line_count: Cell::default(),
                pending_jump: None,
                formatted_cursor: None,
                crlf,
                undo: undo::Undo::default(),
                auto_save: autosave::State::default(),
                pending_save: None,
                pending_write: None,
                server_edit_requires_save: false,
            });
            Ok(index)
        })();
        match result {
            Ok(index) => {
                self.select(index);
                self.close_excess_tabs();
                true
            }
            Err(error) => {
                self.status = format!("{} · {error}", path.display());
                self.last_problem =
                    open_problem::Kind::of_error(&error).map(|kind| open_problem::OpenProblem {
                        path: path.to_path_buf(),
                        kind,
                        size: seen_size,
                    });
                false
            }
        }
    }

    fn select(&mut self, index: usize) {
        self.open_problem = None;
        self.tool = None;
        self.view_clock += 1;
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.viewed = self.view_clock;
        }
        if self.active != Some(index) {
            self.active = Some(index);
            self.reset_suggestions();
            self.focus_editor = true;
        }
    }

    /// Closes the tabs over the limit, the one switched to longest ago first. Tabs with
    /// unsaved changes and the tab in front stay, so nothing is lost.
    fn close_excess_tabs(&mut self) {
        if self.closing != Closing::No {
            return;
        }
        while self.tabs.len() > self.preferences.max_tabs {
            let oldest = self
                .tabs
                .iter()
                .enumerate()
                .filter(|&(index, tab)| {
                    self.active != Some(index)
                        && !tab.dirty()
                        && !tab.saving()
                        && tab.pending_save.is_none()
                })
                .min_by_key(|(_, tab)| tab.viewed)
                .map(|(index, _)| index);
            let Some(index) = oldest else { break };
            self.remove_file_tab(index);
        }
    }

    /// Moves a file tab to `to`, keeping the same tab in front.
    fn move_tab(&mut self, from: usize, to: usize) {
        if self.closing != Closing::No || from == to || from >= self.tabs.len() {
            return;
        }
        let to = to.min(self.tabs.len() - 1);
        let front = self.active.map(|active| self.tabs[active].relative.clone());
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = front.and_then(|path| self.tabs.iter().position(|tab| tab.relative == path));
        self.persist_session();
    }

    /// Open a file the user asked for. A message left by an earlier open goes, unlike
    /// when many tabs are restored at once, where every failure is reported.
    fn open_tab(&mut self, path: &Path) {
        self.last_problem = None;
        if self.load_tab(path) {
            self.status.clear();
            self.open_problem = None;
            self.persist_session();
        } else if let Some(problem) = self.last_problem.take() {
            // Say so where the file would have opened, not only in the status bar.
            self.tool = None;
            self.open_problem = Some(problem);
        }
    }

    fn close_tab(&mut self, index: usize) {
        self.close_files(index..index + 1);
    }

    fn close_files(&mut self, range: std::ops::Range<usize>) {
        if self.closing != Closing::No {
            return;
        }
        let tabs = &self.tabs[range.clone()];
        if tabs
            .iter()
            .any(|tab| tab.saving() || tab.pending_save.is_some())
        {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if let Some(first) = tabs.iter().position(Document::dirty) {
            self.closing = Closing::Files {
                start: range.start,
                revisions: tabs
                    .iter()
                    .map(|tab| (tab.relative.clone(), tab.changes))
                    .collect(),
            };
            self.select(range.start + first);
            return;
        }
        self.remove_files(range);
    }

    fn confirm_file_close(&mut self) {
        let Closing::Files { start, revisions } = &self.closing else {
            return;
        };
        let range = *start..*start + revisions.len();
        let unchanged = self.tabs.get(range.clone()).is_some_and(|tabs| {
            tabs.iter().zip(revisions).all(|(tab, (path, changes))| {
                tab.relative == *path
                    && tab.changes == *changes
                    && !tab.saving()
                    && tab.pending_save.is_none()
            })
        });
        self.closing = Closing::No;
        if unchanged {
            self.remove_files(range);
        } else {
            self.status = t!("editor.tab.close_changed").into_owned();
        }
    }

    fn remove_files(&mut self, range: std::ops::Range<usize>) {
        for index in range.rev() {
            self.remove_file_tab(index);
        }
        self.reset_suggestions();
        self.persist_session();
    }

    fn remove_file_tab(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        self.extensions.close(&tab.relative);
        // Its folding ranges would come for a text a tab opened again may not have.
        self.requests.retain(|request| {
            request.operation != Operation::FoldingRange || request.path != tab.relative
        });
        if let Some(workspace) = &self.workspace
            && let Some((_, cmd)) = language::server(&tab.relative)
        {
            let key = self.server_key(&tab.relative, cmd[0]);
            if let Some(client) = self.clients.get_mut(&key) {
                let _ = client.close(&workspace.root().join(tab.relative));
            }
        }
        self.active = self.active.and_then(|active| {
            if self.tabs.is_empty() {
                None
            } else if active > index {
                Some(active - 1)
            } else {
                Some(active.min(self.tabs.len() - 1))
            }
        });
    }

    fn revert(&mut self) {
        if let (Some(workspace), Some(index)) = (&self.workspace, self.active) {
            let tab = &mut self.tabs[index];
            if tab.saving() {
                self.status = t!("app.status.saving").into_owned();
                return;
            }
            if let Err(error) = tab.reload(&workspace.root().join(&tab.relative)) {
                self.status = error.to_string();
            }
        }
        self.reset_suggestions();
    }

    fn pick_project(&mut self, ctx: &Context) {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            self.open_project(&path, ctx);
        }
    }

    fn reset_suggestions(&mut self) {
        self.reset_popups();
        self.suggest.dismiss();
    }

    /// Close the lists and hints over the editor, leaving the suggestion after the caret.
    fn reset_popups(&mut self) {
        self.dismiss_references();
        self.clear_completions();
        self.hover = None;
        self.queued = None;
        self.code_actions = code_actions::CodeActions::default();
    }

    fn clear_completions(&mut self) {
        self.completion.items.clear();
        self.completion.documented = None;
        self.completion.auto = false;
        self.requests
            .retain(|request| request.operation != Operation::Complete);
    }

    fn ready_server(&self, index: usize) -> Option<(&'static str, String)> {
        let tab = &self.tabs[index];
        if tab.external() {
            return None;
        }
        let (lang, default) = language::server(&tab.relative)?;
        let key = self.server_key(&tab.relative, default[0]);
        self.clients
            .get(&key)
            .filter(|client| client.ready)
            .map(|_| (lang, key))
    }

    fn server_key(&self, path: &Path, default: &str) -> String {
        if !self.custom_lsp {
            return default.into();
        }
        language::server(path)
            .and_then(|(lang, _)| {
                self.workspace
                    .as_ref()?
                    .settings
                    .language_servers
                    .get(lang)
                    .map(|_| lang.to_owned())
            })
            .unwrap_or_else(|| default.to_owned())
    }
}

impl App {
    fn poll(&mut self, ctx: &Context) {
        self.poll_elasticsearch();
        self.poll_elastic_workspace();
        self.poll_http(ctx);
        self.refresh_problems();
        self.poll_database();
        self.poll_frameworks();
        self.poll_runtimes(ctx);
        self.poll_reviews(ctx);
        self.poll_indexing(ctx);
        self.poll_tree_job(ctx);
        self.poll_work_job(ctx);
        self.poll_blame(ctx);
        self.poll_language_servers(ctx);
        self.poll_extensions(ctx);
        #[cfg(feature = "marketplace")]
        self.poll_marketplace(ctx);
        if self.completion.auto && !self.carets.is_multi() {
            let delay = Duration::from_millis(300);
            if self.completion.last_edit.elapsed() >= delay {
                self.completion.auto = false;
                if !self.completion_is_silenced() {
                    self.request(Operation::Complete, ctx, true);
                }
            } else {
                ctx.request_repaint_after(
                    delay.saturating_sub(self.completion.last_edit.elapsed()),
                );
            }
        }
        let running = self.execution.active.is_some();
        self.execution.poll();
        self.git.wanted |= running && self.execution.active.is_none();
        if let Some((stream, result)) = self.execution.finished.take() {
            match stream {
                Stream::Output => self.run_finished(&result, ctx),
                Stream::Terminal => {
                    self.views.failed_command = self
                        .command_history
                        .entries()
                        .last()
                        .filter(|_| !result.success())
                        .cloned();
                }
            }
        }
        self.poll_agent(ctx);
        self.send_queued(ctx);
        self.poll_tasks(ctx);
        self.poll_pending_saves(ctx);
        self.poll_single_save(ctx);
        self.poll_inline();
        self.poll_suggest(ctx);
        self.poll_tests(ctx);
        self.poll_debugger(ctx);
    }

    /// Take the file index once the background walk of the project finishes.
    fn poll_indexing(&mut self, ctx: &Context) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(result) = workspace
            .indexing
            .as_ref()
            .and_then(|job| job.try_recv().ok())
        else {
            return;
        };
        workspace.indexing = None;
        match result {
            Ok((files, tree, branch, excluded_contents)) => {
                workspace.files = files;
                workspace.tree = tree;
                workspace.branch = branch;
                workspace.excluded_contents = excluded_contents;
                self.git.wanted = true;
                self.make = None;
                self.http.collection = None;
                if self.search.open {
                    self.restart_search(ctx);
                }
            }
            Err(error) => self.status = t!("app.status.index_failed", error = error).into_owned(),
        }
    }

    /// Handle what the language servers sent: diagnostics, their requests, and replies.
    fn poll_language_servers(&mut self, ctx: &Context) {
        let mut messages = Vec::new();
        let mut dead = Vec::new();
        for (key, client) in &mut self.clients {
            loop {
                match client.messages.try_recv() {
                    Ok(message) => messages.push((key.clone(), message)),
                    Err(TryRecvError::Disconnected) => {
                        dead.push(key.clone());
                        break;
                    }
                    Err(TryRecvError::Empty) => {
                        // A helper process can keep the output open after a crash.
                        if client.exited() {
                            dead.push(key.clone());
                        } else if client.exiting() {
                            ctx.request_repaint_after(language::EXIT_GRACE);
                        }
                        break;
                    }
                }
            }
        }
        let mut retry = None;
        let mut unusable = Vec::new();
        for (key, message) in messages {
            if let Some(method) = message["method"].as_str() {
                self.server_message(&key, method, &message);
            } else if message["id"].as_u64() == Some(0) {
                match self.server_initialized(&key, &message) {
                    Ok(queued) => retry = queued.or(retry),
                    Err(()) => unusable.push(key),
                }
            } else if let Some(id) = message["id"].as_u64() {
                if self.finish_formatted_save(&key, id, &message, ctx)
                    || self.item_resolved(&key, id, &message)
                {
                    continue;
                }
                if let Some(pending) = self.trace.pending.remove(&id) {
                    self.trace.receive(&pending, &message);
                } else {
                    self.reply(&key, id, &message);
                }
            }
        }
        for key in unusable {
            self.forget_server(&key);
            self.failed_servers.insert(key);
        }
        for key in dead {
            if self.forget_server(&key).is_some() {
                self.server_stopped(&key);
            }
        }
        // A server that answered and then stopped in the same frame is gone: asking it
        // again would start it outside the restart limit.
        if let Some(waiting) = retry.filter(|waiting| self.clients.contains_key(&waiting.server)) {
            self.request(waiting.operation, ctx, waiting.quiet);
        }
    }

    /// The answer `message` of server `key` to request `id`.
    fn reply(&mut self, key: &str, id: u64, message: &Value) {
        // Only the server that was asked answers: another one's ids mean nothing here.
        if let Some(index) = self
            .requests
            .iter()
            .position(|request| request.id == id && request.server == key)
        {
            let request = self.requests.remove(index);
            self.response(&request, message);
        }
    }

    /// The project's language servers were turned on or off: the running ones stop.
    fn servers_changed(&mut self) {
        // What the earlier servers reported must not decide what folds now.
        for tab in &mut self.tabs {
            tab.view.forget_reports();
        }
        self.clients.clear();
        self.failed_servers.clear();
        self.server_crashes.clear();
        self.diagnostics.clear();
        self.requests.clear();
        self.queued = None;
    }

    /// Drop a server and everything waiting for it: its requests, its call hierarchy
    /// lookups, a request queued until it starts, and its diagnostics.
    fn forget_server(&mut self, key: &str) -> Option<Client> {
        let client = self.clients.remove(key)?;
        self.requests.retain(|request| request.server != key);
        if self.trace.server == key && !self.trace.pending.is_empty() {
            self.trace.pending.clear();
            self.trace.error = Some(t!("trace.error.server_stopped").into_owned());
        }
        if self
            .queued
            .as_ref()
            .is_some_and(|waiting| waiting.server == key)
        {
            self.queued = None;
        }
        self.diagnostics.remove(key);
        Some(client)
    }

    /// A server that stopped on its own: quiet requests start it again a few times, then
    /// only an explicit one does.
    fn server_stopped(&mut self, key: &str) {
        let crashes = *self
            .server_crashes
            .entry(key.to_owned())
            .and_modify(|count| *count += 1)
            .or_insert(1);
        let log = self
            .workspace
            .as_ref()
            .map_or_else(String::new, |workspace| {
                let path = language::log_path(workspace.root(), key);
                let path = path.strip_prefix(workspace.root()).unwrap_or(&path);
                t!("app.status.server_log", path = path.display()).into_owned()
            });
        self.status = if crashes > MAX_RESTARTS {
            self.failed_servers.insert(key.to_owned());
            t!(
                "app.status.server_gave_up",
                key = key,
                max = MAX_RESTARTS,
                log = log
            )
            .into_owned()
        } else {
            t!(
                "app.status.server_crashed",
                key = key,
                count = crashes,
                max = MAX_RESTARTS,
                log = log
            )
            .into_owned()
        };
    }

    /// A notification or request from a server: diagnostics are kept, requests answered.
    fn server_message(&mut self, key: &str, method: &str, message: &Value) {
        if method == "textDocument/publishDiagnostics" {
            if let (Ok(uri), Some(diagnostics)) = (
                serde_json::from_value::<url::Url>(message["params"]["uri"].clone()),
                message["params"]["diagnostics"].as_array(),
            ) {
                self.diagnostics.replace(uri, key, diagnostics.clone());
            }
        } else if let Some(id) = message.get("id") {
            let result = match method {
                // A command the server ran changes files, such as a code action's.
                "workspace/applyEdit" => {
                    let applied = self.apply_server_workspace_edit(&message["params"]["edit"]);
                    if let Err(error) = &applied {
                        self.status = format!("Zmiana od serwera: {error}");
                    }
                    json!({"applied": applied.is_ok()})
                }
                "workspace/configuration" => json!(vec![
                    Value::Null;
                    message["params"]["items"]
                        .as_array()
                        .map_or(0, Vec::len)
                ]),
                // Including workspace/workspaceFolders: one root, sent at initialize.
                _ => Value::Null,
            };
            if let Some(client) = self.clients.get_mut(key) {
                let _ = client.send(json!({"id":id,"result":result}));
            }
        }
    }

    /// The reply to initialize: the server is ready, and a request queued until then can
    /// go. An error means the server is unusable.
    fn server_initialized(&mut self, key: &str, message: &Value) -> Result<Option<Waiting>, ()> {
        let Some(client) = self.clients.get_mut(key) else {
            return Ok(None);
        };
        if message.get("error").is_some() {
            self.status = format!("{key}: {}", message["error"]["message"]);
            return Err(());
        }
        client.capabilities = message["result"]["capabilities"].clone();
        let sync = &message["result"]["capabilities"]["textDocumentSync"];
        client.sync_kind = sync
            .as_u64()
            .or_else(|| sync["change"].as_u64())
            .unwrap_or(0);
        client.ready = client
            .send(json!({"method":"initialized","params":{}}))
            .is_ok();
        Ok(
            if client.ready
                && self
                    .queued
                    .as_ref()
                    .is_some_and(|waiting| waiting.server == key)
            {
                self.queued.take()
            } else {
                None
            },
        )
    }

    /// Feed the agent's output to its turn and finish the turn when the CLI exits.
    fn poll_agent(&mut self, ctx: &Context) {
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        let (Some(turn), Some(root)) = (self.agent_turns.last_mut(), root) else {
            return;
        };
        let mut chunk = String::new();
        let result = execution::poll_job(&mut self.agent_job, &mut chunk);
        agent::feed(turn, &root, &chunk);
        if turn.answered {
            // The CLI waits for more input after its result; closing it ends the run.
            if let Some(job) = &mut self.agent_job {
                job.close_input();
            }
        }
        let Some(result) = result else {
            self.next_permission();
            return;
        };
        self.permission = None;
        let Some(turn) = self.agent_turns.last_mut() else {
            return;
        };
        agent::finish_feed(turn, &root);
        turn.result = Some(result);
        if let Some(run) = turn.usage {
            match usage::record(&root, &run) {
                Ok(total) => self.usage_today = total,
                Err(error) => {
                    self.status = t!("app.status.usage_save_failed", error = error).into_owned();
                }
            }
        }
        if let (Some(thread), true) = (&turn.thread, agent::resumable(&turn.purpose))
            && let Some(engine) = agent::ENGINES.iter().find(|e| e.name() == turn.engine)
        {
            self.agent_threads
                .insert((turn.session, *engine), thread.clone());
        }
        self.agent_finished(ctx);
    }

    fn request(&mut self, operation: Operation, ctx: &Context, quiet: bool) {
        match operation {
            Operation::Complete if self.carets.is_multi() => return,
            Operation::Complete => self.request_syntax_completion(),
            Operation::Format if self.active.is_some_and(|index| self.format_locally(index)) => {
                return;
            }
            Operation::References | Operation::Implementation => self.reset_suggestions(),
            _ => {}
        }
        self.request_language_server(operation, ctx, quiet);
    }

    fn request_syntax_completion(&mut self) {
        self.clear_completions();
        self.completion.index = 0;
        self.completion.scroll_to_selection = true;
        if let Some(syntax) = self
            .active
            .and_then(|index| completion::Syntax::at_caret(&self.tabs[index]))
        {
            self.completion.items.push(completion::Item::Syntax(syntax));
        }
        if let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) {
            let local = completion::local_items(self, tab);
            self.completion.items.extend(local);
        }
    }

    /// Keep a request until its server has started. A lookup the editor makes on its own does
    /// not push out what the person asked for.
    fn queue_request(&mut self, server: &str, operation: Operation, quiet: bool) {
        let asked = self
            .queued
            .as_ref()
            .is_some_and(|waiting| waiting.server == server && !waiting.quiet);
        if !(quiet && asked) {
            self.queued = Some(Waiting {
                server: server.to_owned(),
                operation,
                quiet,
            });
        }
    }

    fn request_language_server(&mut self, operation: Operation, ctx: &Context, quiet: bool) {
        let (Some(workspace), Some(index)) = (&self.workspace, self.active) else {
            return;
        };
        let tab = &self.tabs[index];
        let show_local = operation == Operation::Complete && !self.completion.items.is_empty();
        let Some((lang, default)) = request_language(tab, quiet || show_local, &mut self.status)
        else {
            return;
        };
        let key = self.server_key(&tab.relative, default[0]);
        // Never worth starting a server or queueing behind one.
        if operation == Operation::FoldingRange && !self.reports_folding(&key) {
            return;
        }
        if !self.clients.contains_key(&key) {
            if quiet && self.failed_servers.contains(&key) {
                return;
            }
            let command = self
                .custom_lsp
                .then(|| workspace.settings.language_servers.get(lang))
                .flatten()
                .cloned()
                .unwrap_or_else(|| default.iter().map(|arg| (*arg).into()).collect());
            match start_server(self.language_servers, workspace.root(), &key, &command, ctx) {
                Ok(client) => {
                    self.failed_servers.remove(&key);
                    if !quiet {
                        self.server_crashes.remove(&key);
                    }
                    self.clients.insert(key.clone(), client);
                }
                Err(problem) => {
                    self.failed_servers.insert(key.clone());
                    self.status = problem;
                    return;
                }
            }
        }
        let Some(client) = self.clients.get_mut(&key) else {
            return;
        };
        if !client.ready {
            self.queue_request(&key, operation, quiet);
            if !quiet {
                self.status = format!("Uruchamianie {key}…");
            }
            return;
        }
        if operation == Operation::Implementation && !client.supports_implementation() {
            self.status = t!("editor.implementations.unsupported").into_owned();
            return;
        }
        let path = workspace.root().join(&tab.relative);
        let id = self.next_id;
        self.next_id += 1;
        let result = (|| -> io::Result<()> {
            if operation.needs_unsaved_tabs() {
                let custom = self.custom_lsp.then_some(&workspace.settings);
                sync_others(client, &self.tabs, tab, workspace.root(), &key, custom)?;
            }
            let uri = client.sync(&path, lang, &tab.text)?;
            let pos = tab.cursor_position();
            let mut params = json!({"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character}});
            let method = match operation {
                Operation::Complete => "completion",
                Operation::References => {
                    params["context"] = json!({"includeDeclaration":false});
                    "references"
                }
                Operation::Definition => "definition",
                Operation::Implementation => "implementation",
                Operation::Hover => "hover",
                Operation::CallHierarchy => "prepareCallHierarchy",
                Operation::Rename => {
                    params["newName"] = json!(self.rename_to);
                    "rename"
                }
                Operation::CodeActions => {
                    let diagnostics = self.diagnostics.for_server(&uri, &key);
                    params =
                        code_actions::action_params(&uri, &tab.text, tab.view.cursor, diagnostics);
                    "codeAction"
                }
                Operation::Format => {
                    params = formatting::format_params(&uri, self.preferences.indent, tab);
                    "formatting"
                }
                Operation::FoldingRange => {
                    params = json!({"textDocument":{"uri":uri}});
                    "foldingRange"
                }
            };
            client.send(json!({"id":id,"method":format!("textDocument/{method}"),"params":params}))
        })();
        match result {
            Ok(()) => {
                self.requests
                    .retain(|request| request.operation != operation);
                self.requests.push(Request {
                    id,
                    server: key.clone(),
                    operation,
                    path: tab.relative.clone(),
                    changes: tab.changes,
                    cursor: tab.view.cursor,
                    sent: Instant::now(),
                });
                if !quiet {
                    self.status = format!("Zapytanie do {key}…");
                }
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Whether the server of the tab is running, ready and reports folding ranges.
    fn folding_server_ready(&self, index: usize) -> bool {
        let tab = &self.tabs[index];
        let server = (!tab.external()).then(|| language::server(&tab.relative));
        server.flatten().is_some_and(|(_, default)| {
            self.reports_folding(&self.server_key(&tab.relative, default[0]))
        })
    }

    /// Whether a trace can work in the tab. A server starts with the first request, so one
    /// that has not said what it can do yet gets the benefit of the doubt.
    fn can_trace(&self, index: usize) -> bool {
        let tab = &self.tabs[index];
        let server = (!tab.external()).then(|| language::server(&tab.relative));
        server.flatten().is_some_and(|(_, default)| {
            self.clients
                .get(&self.server_key(&tab.relative, default[0]))
                .is_none_or(|client| !client.ready || client.supports_call_hierarchy())
        })
    }

    /// Whether the running server `key` is ready and can report folding ranges.
    fn reports_folding(&self, key: &str) -> bool {
        self.clients.get(key).is_some_and(|client| {
            reports_folding_with(client.ready, &client.capabilities, client.sync_kind)
        })
    }

    /// The blocks a server reported: kept for the file whatever else happened since, as
    /// long as its text is the one they were asked for.
    fn folding_arrived(&mut self, request: &Request, message: &Value) {
        // An error, such as a server still busy with the text, is no answer: the text
        // stays to be asked about again.
        if message.get("error").is_some() {
            return;
        }
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.relative == request.path && tab.changes == request.changes)
        else {
            return;
        };
        let ranges: Vec<(usize, usize)> =
            message["result"]
                .as_array()
                .map_or_else(Vec::new, |ranges| {
                    ranges
                        .iter()
                        .filter_map(|range| {
                            let line = |key: &str| usize::try_from(range[key].as_u64()?).ok();
                            Some((line("startLine")?, line("endLine")?))
                        })
                        .collect()
                });
        // An answer without ranges still ends the asking for this text.
        tab.view
            .folds
            .report(&tab.text, folding::from_ranges(&tab.text, &ranges));
    }

    fn response(&mut self, request: &Request, message: &Value) {
        if request.operation == Operation::FoldingRange {
            self.folding_arrived(request, message);
            return;
        }
        let Some(tab) = self.active.map(|index| &self.tabs[index]) else {
            return;
        };
        if request.path != tab.relative
            || request.changes != tab.changes
            || request.cursor != tab.view.cursor
        {
            return;
        }
        if let Some(error) = message.get("error") {
            self.status = server_error(error);
            return;
        }
        let result = &message["result"];
        self.status.clear();
        match request.operation {
            Operation::Complete => {
                if let Some(items) = result.as_array().or_else(|| result["items"].as_array()) {
                    self.completion.server.clone_from(&request.server);
                    let remaining = 50_usize.saturating_sub(self.completion.items.len());
                    self.completion.items.extend(
                        items
                            .iter()
                            .take(remaining)
                            .cloned()
                            .map(completion::Item::Server),
                    );
                    self.completion.scroll_to_selection = true;
                }
            }
            Operation::References => self.receive_locations(ui::references::Kind::Usages, result),
            Operation::Implementation => {
                self.receive_locations(ui::references::Kind::Implementations, result);
            }
            Operation::Definition => {
                let locations: Vec<_> = language::locations(result).collect();
                if let [location] = locations.as_slice() {
                    self.navigate(location);
                } else {
                    self.usages = locations;
                    self.dock = Some(Dock::Usages);
                }
            }
            Operation::CallHierarchy => {
                // Until now the trace shown, and its lookups, belonged to its own server.
                self.trace.start(request.server.clone(), result);
                self.show_tool(tools::Tool::Trace);
            }
            Operation::Rename => self.apply_rename(result),
            Operation::CodeActions => self.code_actions_arrived(result),
            Operation::Format => self.formatted(result),
            Operation::FoldingRange => {}
            Operation::Hover => {
                let parts = documentation::hover_parts(&result["contents"]);
                self.hover = (!parts.is_empty()).then_some(parts);
            }
        }
    }

    fn navigate(&mut self, location: &Location) {
        if let Ok(path) = location.uri.to_file_path() {
            self.open_at(&path, location.range.start);
        }
    }

    fn open_at(&mut self, path: &Path, position: language::Position) {
        self.open_at_selection(path, position, 0);
    }

    fn open_at_selection(&mut self, path: &Path, position: language::Position, length: usize) {
        let here = self.here();
        if self.load_tab(path) {
            self.status.clear();
            if let Some(here) = here {
                if self.back.last() != Some(&here) {
                    self.back.push(here);
                    if self.back.len() > 100 {
                        self.back.remove(0);
                    }
                }
                self.forward.clear();
            }
            self.persist_session();
            if let Some(index) = self.active {
                let tab = &mut self.tabs[index];
                let start = language::offset(&tab.text, position);
                tab.queue_jump(start..start + length);
            }
            self.focus_editor = true;
        }
    }

    fn insert_completion(&mut self, index: usize) {
        let (Some(item), Some(active)) = (self.completion.items.get(index), self.active) else {
            return;
        };
        let tab = &mut self.tabs[active];
        let selection = item.apply(tab);
        tab.changes += 1;
        tab.queue_jump(selection);
        self.focus_editor = true;
        self.reset_suggestions();
    }

    fn find_next(&mut self) {
        if self.find.text.is_empty() {
            return;
        }
        if let Some(tab) = self.active.map(|index| &mut self.tabs[index]) {
            let after = byte_at(&tab.text, tab.view.cursor)
                .saturating_add(1)
                .min(tab.text.len());
            let next = tab
                .text
                .match_indices(&self.find.text)
                .map(|(i, _)| i)
                .find(|i| *i >= after)
                .or_else(|| tab.text.find(&self.find.text));
            if let Some(next) = next {
                tab.jump_to(tab.text[..next].chars().count());
            } else {
                self.status = t!("app.status.no_matches").into_owned();
            }
        }
    }
}

/// Start a language server, or say why it did not start.
fn start_server(
    enabled: bool,
    root: &Path,
    key: &str,
    command: &[String],
    ctx: &Context,
) -> Result<Client, String> {
    if !enabled {
        return Err(t!("lsp.disabled").into_owned());
    }
    Client::start(root, key, command, ctx.clone()).map_err(|error| {
        if command.first().is_some_and(|program| program == "phpactor") {
            t!("lsp.phpactor_start_failed", error = error).into_owned()
        } else {
            t!("lsp.start_failed", key = key, error = error).into_owned()
        }
    })
}

/// Whether `path` is in `/tmp` or in the system's temporary folder, which scratch projects,
/// downloads and test runs live in.
fn is_temporary(path: &Path, temp_dir: &Path) -> bool {
    let temp_dir = dunce::canonicalize(temp_dir).unwrap_or_else(|_| temp_dir.to_path_buf());
    [
        Path::new("/tmp"),
        Path::new("/private/tmp"),
        temp_dir.as_path(),
    ]
    .iter()
    .any(|temporary| path.starts_with(temporary))
}

/// The recent projects, or none when the list is missing or unreadable. Projects in
/// temporary folders are dropped, and the list is saved again without them.
fn read_recent(path: Option<&Path>) -> Vec<PathBuf> {
    read_recent_without(path, &std::env::temp_dir())
}

fn read_recent_without(path: Option<&Path>, temp_dir: &Path) -> Vec<PathBuf> {
    let listed: Vec<PathBuf> = path
        .and_then(|path| workspace::read_json(path).ok())
        .unwrap_or_default();
    let kept: Vec<PathBuf> = listed
        .iter()
        .filter(|project| !is_temporary(project, temp_dir))
        .cloned()
        .collect();
    if kept.len() != listed.len()
        && let Some(path) = path
    {
        let _ = workspace::write_json(path, &kept);
    }
    kept
}

fn request_language(
    tab: &Document,
    quiet: bool,
    status: &mut String,
) -> Option<(&'static str, &'static [&'static str])> {
    let server = (!tab.external())
        .then(|| language::server(&tab.relative))
        .flatten();
    if server.is_none() && !quiet {
        *status = if tab.external() {
            t!("app.status.no_server_external").into_owned()
        } else {
            t!("app.status.no_server").into_owned()
        };
    }
    server
}

fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(byte, _)| byte)
}

fn texture(ctx: &Context, name: &str, png: &[u8]) -> Option<egui::TextureHandle> {
    let rgba = image::load_from_memory(png).ok()?.to_rgba8();
    let data = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Some(ctx.load_texture(name, data, egui::TextureOptions::LINEAR))
}

/// A fixed-size bar. Its border is the panel separator line: a frame stroke would push the
/// frame past the exact size, and the clipped part leaves a one-pixel gap.
fn bar(fill: Color32) -> Frame {
    Frame::new().fill(fill).inner_margin(8.0)
}

fn caption(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).color(pal().muted).size(11.0).strong());
}

impl App {
    fn saving_files(&self) -> bool {
        self.tabs.iter().any(Document::saving)
            || self.single.as_ref().is_some_and(single::File::saving)
    }

    /// Whether closing the window asks first: the setting, or something that would be lost.
    fn close_needs_asking(&self) -> bool {
        self.preferences.confirm_quit || self.close_requires_confirmation()
    }

    fn close_requires_confirmation(&self) -> bool {
        self.tabs.iter().any(Document::dirty)
            || self.single.as_ref().is_some_and(single::File::dirty)
            || self.tasks.running() > 0
    }
}

impl eframe::App for App {
    /// Hairline gaps between panels show this colour; the default is near-black and flickers.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        pal().line.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, #[cfg(feature = "minimal")] _gl: Option<&eframe::glow::Context>) {
        if self.window_changed.is_some() {
            self.save_preferences();
        }
        self.shutdown();
    }

    /// eframe runs this also while the window is hidden or minimized, when `ui` is not
    /// called, so background results, saves and closing go on.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.background(ctx);
    }

    fn ui(&mut self, root: &mut Ui, _: &mut eframe::Frame) {
        self.draw(root);
    }
}

/// What [`eframe::App`] runs, callable without a native window so QA scenarios can drive
/// the real app.
impl App {
    /// Stop the extension host and the language servers.
    fn shutdown(&mut self) {
        self.elastic_host.stop();
        self.extensions.stop();
        language::stop_all(self.clients.drain().map(|(_, client)| client));
    }

    /// Everything that is not drawing: background results, saves and closing.
    fn background(&mut self, ctx: &Context) {
        self.track_window(ctx);
        if self.closing != Closing::Allowed && ctx.input(|input| input.viewport().close_requested())
        {
            if self.saving_files() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.status = t!("app.status.saving").into_owned();
                self.closing = Closing::AfterSave;
            } else if self.close_needs_asking() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.closing = Closing::Asking;
            }
        }
        self.poll(ctx);
        if self.closing == Closing::AfterSave && !self.saving_files() {
            if self.close_needs_asking() {
                self.closing = Closing::Asking;
            } else {
                self.closing = Closing::No;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Draw one frame of the whole window.
    fn draw(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        // Before drawing: the project tree's rows are the ones drawn last frame.
        self.handle_drops(ctx);
        if self.workspace.is_none() && self.single.is_some() {
            self.single_view(root);
            chrome::resize_edges(ctx);
            return;
        }
        if self.workspace.is_none() {
            self.welcome(root);
            self.closing_window(ctx);
            chrome::resize_edges(ctx);
            return;
        }
        self.shortcuts(ctx);
        self.titlebar(root);
        self.statusbar(root);
        self.rail(root);
        if self.sidebar_open {
            self.project_sidebar(root);
        }
        // The agent and the HTTP panel share the right side: the agent wins when both are asked for.
        if self.agent {
            self.http.shown = false;
            self.agent_panel(root);
        } else if self.http.shown {
            self.http_side_panel(root);
        }
        self.workbench(root);
        self.dialogs(ctx);
        self.editing_dialogs(ctx);
        self.project_search(ctx);
        self.run_editor_window(ctx);
        self.shelves_window(ctx);
        self.proposal_window(ctx);
        self.trace_window(ctx);
        self.review_window(ctx);
        self.commit_window(ctx);
        self.prune_tools();
        if self.tool.is_some_and(|tool| {
            !matches!(
                tool,
                tools::Tool::Elasticsearch | tools::Tool::Settings | tools::Tool::Compare
            )
        }) && self.tool_rect.is_none()
            && !(self.dock.is_some() && self.dock_max)
        {
            ctx.request_repaint();
        }
        self.diff_window(ctx);
        self.compare_window(ctx);
        self.stash_branch_window(ctx);
        self.rewrite_window(ctx);
        self.branches_window(ctx);
        self.discard_window(ctx);
        self.hunk_window(ctx);
        self.guard_window(ctx);
        self.push_window(ctx);
        self.hook_window(ctx);
        self.hunks_window(ctx);
        self.conflict_window(ctx);
        self.agent_windows(ctx);
        self.permission_window(ctx);
        self.inline_window(ctx);
        self.poll_git(ctx);
        self.auto_save_tabs(ctx);
        chrome::resize_edges(ctx);
    }
}

fn main() -> eframe::Result {
    if let Some(scripts) = qa::live::scripts_from_args(std::env::args_os()) {
        return qa::live::run(scripts);
    }
    let initial = std::env::args_os().nth(1).map(PathBuf::from);
    let saved = preferences::Preferences::load(preferences::path().as_deref());
    i18n::apply(saved.language);
    eframe::run_native(
        "Neruvik",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size(saved.window_size())
                .with_maximized(saved.window.is_some_and(|window| window.maximized))
                .with_min_inner_size(preferences::MIN_WINDOW)
                .with_fullsize_content_view(cfg!(target_os = "macos"))
                .with_title_shown(!cfg!(target_os = "macos"))
                .with_titlebar_shown(!cfg!(target_os = "macos"))
                .with_titlebar_buttons_shown(!cfg!(target_os = "macos"))
                .with_decorations(!chrome::custom_frame())
                .with_app_id("neruvik-ide")
                .with_icon(
                    eframe::icon_data::from_png_bytes(include_bytes!("../assets/neruvik-icon.png"))
                        .unwrap_or_default(),
                ),
            centered: true,
            ..Default::default()
        },
        Box::new(move |cc| {
            chrome::install_native_fonts(&cc.egui_ctx);
            chrome::enable_window_shadow(cc);
            let open_last = initial.is_none();
            let mut app = App::new(&cc.egui_ctx, initial);
            theme::apply(&cc.egui_ctx, &app.preferences.theme);
            if open_last {
                app.open_single_recent(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}

/// Runs a context pass for a test and discards its texture changes: egui asserts that
/// they are handled when the output is dropped.
#[cfg(test)]
pub(crate) trait RunUiQuiet {
    fn run_ui_quiet(&self, input: egui::RawInput, run_ui: impl FnMut(&mut Ui)) -> egui::FullOutput;
}

#[cfg(test)]
impl RunUiQuiet for Context {
    fn run_ui_quiet(&self, input: egui::RawInput, run_ui: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let mut output = self.run_ui(input, run_ui);
        output.textures_delta.clear();
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_file_from_outside_stays_out_of_the_project() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        let outside = temp.path().join("notes.md");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        fs::write(&outside, "# notes\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);

        editor.open_tab(&dunce::canonicalize(&outside)?);
        editor.open_tab(&dunce::canonicalize(root.join("main.rs"))?);
        assert!(editor.tabs[0].external());
        assert_eq!(editor.tabs[1].relative, PathBuf::from("main.rs"));
        editor.select(0);
        editor.tabs[0].text.push_str("edited\n");
        editor.save(&ctx);
        assert_eq!(fs::read_to_string(&outside)?, "# notes\nedited\n");
        assert!(!root.join("notes.md").exists());

        editor.open_project(&root, &ctx);
        assert_eq!(editor.tabs.len(), 1);
        assert_eq!(editor.tabs[0].relative, PathBuf::from("main.rs"));
        Ok(())
    }

    #[test]
    fn scratch_and_open_tabs_survive_reopening_the_project() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("main.rs"));
        let project = &editor.workspace.as_ref().unwrap().project;
        let scratch = project.create_scratch("pomysł.php")?;
        editor.open_tab(&scratch);
        editor.tabs[1].text = "<?php echo 'test';\n".into();
        editor.save(&ctx);
        assert_eq!(fs::read_to_string(scratch)?, "<?php echo 'test';\n");
        editor.open_project(root, &ctx);
        assert_eq!(editor.active, Some(1));
        assert_eq!(editor.tabs.len(), 2);
        assert_eq!(
            editor.tabs[1].relative,
            PathBuf::from(".neruvik/scratches/pomysł.php")
        );
        fs::write(root.join("main.rs"), "// change outside Neruvik\n")?;
        editor.select(0);
        editor.tabs[0].text = "fn changed() {}\n".into();
        editor.save(&ctx);
        assert_eq!(
            fs::read_to_string(root.join("main.rs"))?,
            "// change outside Neruvik\n"
        );
        assert!(editor.tabs[0].dirty());
        Ok(())
    }

    #[test]
    fn saving_keeps_the_file_line_endings() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("windows.php"), "<?php\r\necho 1;\r\n")?;
        fs::write(root.join("mixed.txt"), "a\r\nb\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);

        editor.open_tab(Path::new("windows.php"));
        assert!(editor.tabs[0].crlf);
        assert_eq!(editor.tabs[0].text, "<?php\necho 1;\n");
        editor.tabs[0].text = "<?php\necho 1;\r\necho 2;\n".into();
        editor.save(&ctx);
        assert_eq!(
            fs::read_to_string(root.join("windows.php"))?,
            "<?php\r\necho 1;\r\necho 2;\r\n"
        );
        assert!(!editor.tabs[0].dirty());

        editor.open_tab(Path::new("mixed.txt"));
        assert!(!editor.tabs[1].crlf);
        editor.tabs[1].text.push_str("c\n");
        editor.save(&ctx);
        assert_eq!(fs::read_to_string(root.join("mixed.txt"))?, "a\r\nb\nc\n");
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn a_crashed_server_drops_its_requests_and_restarts_a_few_times() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let _serial = language::one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        // Its helper keeps the output open, so only the process ending tells.
        let server = temp.path().join("crashing.sh");
        let helpers = temp.path().join("helpers");
        fs::write(
            &server,
            format!(
                "#!/bin/sh\nsleep 1000 &\necho $! >> '{}'\nexit 1\n",
                helpers.display()
            ),
        )?;
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755))?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.custom_lsp = true;
        if let Some(workspace) = &mut editor.workspace {
            workspace.settings.language_servers.insert(
                "rust".into(),
                vec!["/bin/sh".into(), server.display().to_string()],
            );
        }
        editor.open_tab(Path::new("main.rs"));
        let root = dunce::canonicalize(&root)?;
        let main = url::Url::from_file_path(root.join("main.rs")).expect("file url");
        let notes = url::Url::from_file_path(root.join("notes.txt")).expect("file url");
        let manifest = url::Url::from_file_path(root.join("Cargo.toml")).expect("file url");
        let crash = |editor: &mut App| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while editor.clients.contains_key("rust") && std::time::Instant::now() < deadline {
                editor.poll_language_servers(&ctx);
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                !editor.clients.contains_key("rust"),
                "the server did not stop"
            );
        };

        editor.request(Operation::Hover, &ctx, false);
        assert!(editor.clients.contains_key("rust"));
        assert!(editor.queued.is_some());
        // Diagnostics belong to the server that published them, whatever the file.
        let publish = |editor: &mut App, server: &str, uri: &url::Url| {
            editor.server_message(
                server,
                "textDocument/publishDiagnostics",
                &json!({"params": {"uri": uri, "diagnostics": [{"message": server}]}}),
            );
        };
        publish(&mut editor, "rust", &main);
        publish(&mut editor, "rust", &manifest);
        publish(&mut editor, "go", &notes);
        for (id, server) in [(90, "rust"), (91, "go")] {
            editor.requests.push(Request {
                id,
                server: server.into(),
                operation: Operation::Definition,
                path: PathBuf::from("main.rs"),
                changes: 0,
                cursor: 0,
                sent: Instant::now(),
            });
        }
        crash(&mut editor);
        assert!(editor.queued.is_none());
        assert_eq!(
            editor.requests.iter().map(|r| r.id).collect::<Vec<_>>(),
            [91]
        );
        assert!(editor.diagnostics.for_uri(&main).next().is_none());
        assert!(editor.diagnostics.for_uri(&manifest).next().is_none());
        assert!(editor.diagnostics.for_uri(&notes).next().is_some());
        assert!(editor.status.contains("(1 of 3)"), "{}", editor.status);
        assert!(
            editor.status.contains(".neruvik/logs/lsp-rust.log"),
            "{}",
            editor.status
        );

        for _ in 0..MAX_RESTARTS {
            editor.request(Operation::Hover, &ctx, true);
            assert!(
                editor.clients.contains_key("rust"),
                "a quiet request restarts it"
            );
            crash(&mut editor);
        }
        assert!(editor.failed_servers.contains("rust"));
        assert!(
            editor.status.contains("will not come back"),
            "{}",
            editor.status
        );
        editor.request(Operation::Hover, &ctx, true);
        assert!(!editor.clients.contains_key("rust"));

        editor.request(Operation::Hover, &ctx, false);
        assert!(
            editor.clients.contains_key("rust"),
            "an explicit request still starts it"
        );
        assert!(!editor.server_crashes.contains_key("rust"));
        crash(&mut editor);

        language::stop_all(std::iter::empty());
        let pids = fs::read_to_string(&helpers)?;
        assert_eq!(pids.lines().count(), 5);
        for pid in pids.lines() {
            let pid: libc::pid_t = pid.trim().parse().expect("a pid");
            // SAFETY: signal 0 only checks that the process exists.
            let alive = || unsafe { libc::kill(pid, 0) } == 0;
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while alive() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(!alive(), "helper {pid} outlived its server");
        }
        Ok(())
    }

    /// A call hierarchy shown, and its lookups, stay with their server until the trace
    /// that replaces them arrives from another.
    #[test]
    fn a_new_trace_belongs_to_the_server_that_sent_it() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("main.go"), "package main\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(temp.path(), &ctx);
        editor.open_tab(Path::new("main.go"));
        editor.trace.server = "rust".into();
        let request = Request {
            id: 7,
            server: "go".into(),
            operation: Operation::CallHierarchy,
            path: PathBuf::from("main.go"),
            changes: 0,
            cursor: 0,
            sent: Instant::now(),
        };
        editor.response(&request, &json!({"id": 7, "result": [{"name": "main"}]}));
        assert_eq!(editor.trace.server, "go");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn implementation_lookup_checks_server_support_before_sending() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = dunce::canonicalize(project.path())?;
        let path = Path::new("main.rs");
        fs::write(root.join(path), "trait Read {}\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.open_tab(path);
        let server = "rust-analyzer";
        let command = ["/bin/sh".into(), "-c".into(), "cat > requests.log".into()];
        let mut client = Client::start(&root, server, &command, ctx.clone())?;
        client.ready = true;
        editor.clients.insert(server.into(), client);

        editor.request(Operation::Implementation, &ctx, false);
        assert!(editor.requests.is_empty());
        assert_ne!(editor.status, "");

        editor
            .clients
            .get_mut(server)
            .expect("test client")
            .capabilities = json!({"implementationProvider": {}});
        editor.request(Operation::Implementation, &ctx, false);
        assert!(editor.requests.iter().any(|request| {
            request.server == server && request.operation == Operation::Implementation
        }));
        let log = root.join("requests.log");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if fs::read_to_string(&log)
                .is_ok_and(|text| text.contains(r#""method":"textDocument/implementation""#))
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the language server did not receive the implementation request");
    }

    #[cfg(unix)]
    #[test]
    fn a_trace_is_offered_until_the_server_is_known_not_to_support_it() -> io::Result<()> {
        let _serial = language::one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        fs::write(root.join("notes.txt"), "plain text\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.open_tab(Path::new("main.rs"));
        editor.open_tab(Path::new("notes.txt"));
        assert!(editor.can_trace(0), "the first request starts the server");
        assert!(!editor.can_trace(1), "no server knows plain text");

        let command = ["/bin/sh".into(), "-c".into(), "cat > requests.log".into()];
        let key = language::server(Path::new("main.rs"))
            .expect("a Rust server")
            .1[0];
        editor.clients.insert(
            key.into(),
            Client::start(&root, key, &command, ctx.clone())?,
        );
        assert!(editor.can_trace(0), "the server has not answered yet");
        for (capabilities, expected) in [
            (json!({}), false),
            (json!({"callHierarchyProvider": false}), false),
            (json!({"callHierarchyProvider": true}), true),
            (json!({"callHierarchyProvider": {}}), true),
        ] {
            let client = editor.clients.get_mut(key).expect("test client");
            client.ready = true;
            client.capabilities = capabilities;
            assert_eq!(editor.can_trace(0), expected);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_answers_and_stops_in_one_frame_is_not_asked_again() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let _serial = language::one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        let server = temp.path().join("answers-and-stops.sh");
        let reply = r#"{"jsonrpc":"2.0","id":0,"result":{"capabilities":{}}}"#;
        fs::write(
            &server,
            format!(
                "#!/bin/sh\nprintf 'Content-Length: {}\\r\\n\\r\\n%s' '{reply}'\nexit 1\n",
                reply.len()
            ),
        )?;
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755))?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.custom_lsp = true;
        if let Some(workspace) = &mut editor.workspace {
            workspace.settings.language_servers.insert(
                "rust".into(),
                vec!["/bin/sh".into(), server.display().to_string()],
            );
        }
        editor.open_tab(Path::new("main.rs"));

        editor.request(Operation::Hover, &ctx, false);
        assert!(editor.queued.is_some());
        // Hand the poll the reply and the end of the output together, as one frame
        // would see them.
        let client = editor.clients.get_mut("rust").expect("the started server");
        let (sender, messages) = std::sync::mpsc::channel();
        let output = std::mem::replace(&mut client.messages, messages);
        let reply = output
            .recv_timeout(Duration::from_secs(3))
            .expect("the reply to initialize");
        assert_eq!(reply["id"], 0);
        sender.send(reply).expect("an open channel");
        drop(sender);
        editor.poll_language_servers(&ctx);

        assert!(
            !editor.clients.contains_key("rust"),
            "the stopped server was started again"
        );
        assert_eq!(editor.server_crashes.get("rust"), Some(&1));
        assert!(editor.queued.is_none());
        language::stop_all(std::iter::empty());
        Ok(())
    }

    #[test]
    fn restoring_tabs_reports_every_missing_file() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("first.txt"), "a\n")?;
        fs::write(root.join("kept.txt"), "b\n")?;
        fs::write(root.join("second.txt"), "c\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("first.txt"));
        editor.open_tab(Path::new("kept.txt"));
        editor.open_tab(Path::new("second.txt"));
        fs::remove_file(root.join("first.txt"))?;
        fs::remove_file(root.join("second.txt"))?;

        let mut reopened = App::new(&ctx, None);
        reopened.recent_path = None;
        reopened.open_project(root, &ctx);
        assert_eq!(reopened.tabs.len(), 1);
        assert!(
            reopened.status.contains("first.txt ·"),
            "{}",
            reopened.status
        );
        assert!(
            reopened.status.contains("second.txt ·"),
            "{}",
            reopened.status
        );
        Ok(())
    }

    #[test]
    fn a_project_file_with_doubled_carriage_returns_can_still_be_saved() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        // As the old pasted-CRLF bug left files.
        fs::write(root.join("notes.txt"), "a\r\r\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("notes.txt"));

        editor.tabs[0].text.push_str("b\n");
        editor.save(&ctx);
        assert!(!editor.tabs[0].dirty(), "{}", editor.status);
        assert_eq!(fs::read_to_string(root.join("notes.txt"))?, "a\r\nb\r\n");

        editor.tabs[0].text.push_str("c\n");
        editor.save(&ctx);
        assert!(!editor.tabs[0].dirty(), "{}", editor.status);
        assert_eq!(
            fs::read_to_string(root.join("notes.txt"))?,
            "a\r\nb\r\nc\r\n"
        );

        // An external change can restore the old line endings without changing the text.
        fs::write(root.join("notes.txt"), "a\r\r\nb\r\nc\r\n")?;
        editor.tabs[0].text.push_str("d\n");
        editor.tabs[0].changes += 1;
        editor.save_automatically(0, &ctx);
        crate::save::wait_for_writes(&mut editor, &ctx);
        assert!(editor.tabs[0].dirty());
        assert_eq!(
            fs::read_to_string(root.join("notes.txt"))?,
            "a\r\r\nb\r\nc\r\n"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_open_their_target_and_save_into_it() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(root.join("docs"))?;
        fs::write(root.join("docs/real.txt"), "one\n")?;
        fs::write(temp.path().join("other.txt"), "outside\n")?;
        std::os::unix::fs::symlink("docs/real.txt", root.join("link.txt"))?;
        std::os::unix::fs::symlink("../other.txt", root.join("outside.txt"))?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);

        editor.open_tab(Path::new("outside.txt"));
        assert!(editor.tabs.is_empty());
        assert!(editor.status.contains("outside the project"));

        editor.open_tab(Path::new("link.txt"));
        assert_eq!(editor.tabs[0].relative, PathBuf::from("docs/real.txt"));
        assert!(editor.status.is_empty(), "{}", editor.status);
        editor.tabs[0].text.push_str("two\n");
        editor.save(&ctx);
        assert!(!editor.tabs[0].dirty());
        assert_eq!(
            fs::read_to_string(root.join("docs/real.txt"))?,
            "one\ntwo\n"
        );
        assert!(fs::symlink_metadata(root.join("link.txt"))?.is_symlink());
        Ok(())
    }

    fn wait_for_php(
        editor: &mut App,
        ctx: &Context,
        operation: Operation,
        received: impl Fn(&App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            editor.request(operation, ctx, false);
            let retry = Instant::now() + Duration::from_millis(750);
            while Instant::now() < retry {
                editor.poll(ctx);
                if received(editor) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        panic!("No expected Phpactor result received: {}", editor.status);
    }

    fn counts_the_matches(part: &documentation::Part) -> bool {
        matches!(part, documentation::Part::Markdown(text) if text.contains("Counts the matches."))
    }

    /// Selects the suggestion and waits for the server to resolve its documentation.
    fn expect_documentation(
        editor: &mut App,
        ctx: &Context,
        wanted: impl Fn(&completion::Item) -> bool,
    ) {
        editor.completion.index = editor
            .completion
            .items
            .iter()
            .position(wanted)
            .expect("a suggestion to document");
        editor.document_selected();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            editor.poll(ctx);
            let documented = editor.completion.documented.as_ref();
            if documented.is_some_and(|documented| documented.parts.iter().any(counts_the_matches))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("No documentation received: {}", editor.status);
    }

    const PHP_DECLARATION: &str =
        "<?php\nnamespace Demo;\nclass Search { public function find(): int { return 1; } }\n";
    const PHP_ACTION: &str =
        "<?php\nnamespace Demo;\nfunction run(): int { return (new Search())->find(); }\n";

    fn php_composer_project() -> io::Result<tempfile::TempDir> {
        let temp = tempfile::Builder::new().prefix("neruvik-php-").tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::write(
            root.join("composer.json"),
            serde_json::to_vec(&json!({
                "name": "neruvik/lsp-test",
                "version": "1.0.0",
                "autoload": {"psr-4": {"Demo\\": "src/"}}
            }))?,
        )?;
        fs::write(root.join("src/Search.php"), PHP_DECLARATION)?;
        fs::write(root.join("src/Action.php"), PHP_ACTION)?;
        let composer = workspace::tool("composer")
            .args(["dump-autoload", "--no-plugins", "--no-scripts"])
            .current_dir(root)
            .output()?;
        assert!(
            composer.status.success(),
            "{}",
            String::from_utf8_lossy(&composer.stderr)
        );
        Ok(temp)
    }

    #[test]
    #[ignore = "requires Phpactor and Composer on PATH"]
    fn phpactor_completes_navigates_and_reports_diagnostics() -> io::Result<()> {
        let _serial = language::one_at_a_time();
        let temp = php_composer_project()?;
        let root = temp.path();
        let search_path = Path::new("src/Search.php");
        let broken_path = Path::new("src/Broken.php");
        fs::write(root.join(broken_path), "<?php\nfunction broken( {\n")?;

        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        // Documented here only, so that the positions the other tests look for stay.
        fs::write(
            root.join(search_path),
            PHP_DECLARATION.replace(
                "public function",
                "/** Counts the matches. */ public function",
            ),
        )?;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("src/Action.php"));
        editor.tabs[0].view.cursor = PHP_ACTION.find("find").expect("method name in fixture") + 2;
        let is_find = |item: &completion::Item| item.presentation().0.starts_with("find");
        wait_for_php(&mut editor, &ctx, Operation::Complete, |editor| {
            editor.completion.items.iter().any(is_find)
        });
        expect_documentation(&mut editor, &ctx, is_find);
        wait_for_php(&mut editor, &ctx, Operation::Hover, |editor| {
            editor.hover.iter().flatten().any(counts_the_matches)
        });
        wait_for_php(&mut editor, &ctx, Operation::Definition, |editor| {
            editor
                .active
                .map(|index| editor.tabs[index].relative.as_path())
                == Some(search_path)
        });

        editor.open_tab(broken_path);
        let broken_uri = language::uri(&dunce::canonicalize(root)?.join(broken_path))?;
        wait_for_php(&mut editor, &ctx, Operation::Hover, |editor| {
            editor.diagnostics.for_uri(&broken_uri).next().is_some()
        });
        Ok(())
    }

    #[test]
    #[ignore = "requires Phpactor and Composer on PATH"]
    fn php_method_usages_reach_the_editor_and_navigate_to_the_call() -> io::Result<()> {
        let _serial = language::one_at_a_time();
        let temp = php_composer_project()?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(temp.path(), &ctx);
        editor.open_tab(Path::new("src/Search.php"));
        editor.tabs[0].view.cursor = PHP_DECLARATION
            .find("find")
            .expect("method name in fixture")
            + 2;

        wait_for_php(&mut editor, &ctx, Operation::References, |editor| {
            editor
                .references
                .as_ref()
                .is_some_and(|references| !references.is_empty())
        });
        assert!(editor.dock != Some(Dock::Usages));
        editor.pin_references();
        let location = editor
            .usages
            .iter()
            .find(|location| location.uri.as_str().ends_with("/Action.php"))
            .cloned()
            .unwrap_or_else(|| panic!("{}; {:?}", editor.status, editor.usages));
        assert!(editor.dock == Some(Dock::Usages));
        editor.navigate(&location);
        assert_eq!(
            editor.active.map(|index| &editor.tabs[index].relative),
            Some(&PathBuf::from("src/Action.php"))
        );
        assert!(
            editor.tabs[editor.active.expect("opened tab")]
                .pending_jump
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn projects_in_temporary_folders_are_not_remembered() {
        let temp = Path::new("/var/scratch");
        assert!(is_temporary(Path::new("/tmp/project"), temp));
        assert!(is_temporary(Path::new("/private/tmp/project"), temp));
        assert!(is_temporary(Path::new("/var/scratch/a/b"), temp));
        assert!(!is_temporary(Path::new("/home/me/tmp/project"), temp));
        assert!(!is_temporary(Path::new("/tmpfs/project"), temp));
        assert!(!is_temporary(Path::new("/home/me/project"), temp));
    }

    #[test]
    fn opening_a_temporary_project_leaves_the_recent_list_without_it() -> io::Result<()> {
        let kept = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        // The test's own folders are temporary too, so seed the list with one of them
        // plus a project that is not.
        let home_project = PathBuf::from("/home/someone/project");
        let root = dunce::canonicalize(kept.path())?;
        editor.recent = vec![root, home_project.clone()];
        editor.open_project(kept.path(), &ctx);
        assert_eq!(editor.recent, vec![home_project]);
        Ok(())
    }

    #[test]
    fn temporary_projects_already_in_the_recent_list_are_dropped_at_startup() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let list = dir.path().join("recent.json");
        let temp = Path::new("/var/scratch");
        let projects = [
            "/tmp/old-checkout",
            "/home/me/project",
            "/var/scratch/a",
            "/work/other",
        ];
        workspace::write_json(&list, &projects)?;
        let kept = read_recent_without(Some(&list), temp);
        assert_eq!(
            kept,
            [
                PathBuf::from("/home/me/project"),
                PathBuf::from("/work/other")
            ]
        );
        // The file no longer holds them either, so they do not come back.
        let saved: Vec<PathBuf> = workspace::read_json(&list)?;
        assert_eq!(saved, kept);
        assert_eq!(read_recent_without(None, temp), Vec::<PathBuf>::new());
        Ok(())
    }
}
