#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// Use the shared catalog with rust-i18n's default (unminified) keys.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
#[macro_use]
extern crate rust_i18n;

mod agent;
mod app;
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
mod encoding;
mod exclusions;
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
mod large_file;
mod make;
mod map;
mod map_graph;
mod merge;
mod native_plugins;
mod open_problem;
mod output_links;
mod panes;
mod permission;
mod phpdoc;
mod picture;
mod plugin_ui;
mod preferences;
mod preview;
mod problems;
mod proposal;
mod pty;
mod qa;
mod query_files;
mod recipes;
mod review;
mod run_targets;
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
#[cfg(test)]
mod timing;
mod tool_windows;
mod tools;
mod trace;
mod tree_actions;
mod tree_ops;
mod trust;
mod ui;
mod undo;
mod usage;
mod watch;
mod welcome;
mod workspace;
mod worktree;

use app::document::{FileText, Format};
#[cfg(test)]
use app::lsp::reports_folding_with;
use app::lsp::server_error;
use app::project::{Indexing, read_recent};
use app::tree::{Tree, TreeAction, TreeSelection, file_badge};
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

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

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
    /// What the exclusions of the project led to when it was last read.
    exclusions: exclusions::Found,
    settings: Settings,
    /// What the person allowed the agent in this project, kept outside the project.
    trust: trust::Project,
    /// The project has its own Claude settings, skipped until it is trusted.
    claude_settings: bool,
    plugins: Vec<neruvik_framework::Detected>,
    framework_probe: Option<Receiver<Vec<neruvik_framework::Detected>>>,
    /// The configurations of the person, then the detected ones.
    runs: Vec<RunConfig>,
    /// What the project has to run, also what is hidden or taken over by the person.
    detected: Vec<RunConfig>,
}

struct Document {
    relative: PathBuf,
    /// When the tab was last switched to, by [`App::view_clock`]: the oldest closes first
    /// once more tabs are open than the setting allows.
    viewed: u64,
    text: String,
    saved: String,
    /// The file exactly as last read or written, to notice a change made elsewhere.
    disk: Vec<u8>,
    disk_generation: u64,
    changes: u64,
    /// What the editor on screen shows of it.
    view: ui::editor::ViewState,
    cached_position: Cell<Option<(u64, usize, language::Position)>>,
    cached_line_count: Cell<Option<(u64, usize)>>,
    pending_jump: Option<PendingJump>,
    formatted_cursor: Option<usize>,
    /// How the text goes to disk.
    format: Format,
    undo: undo::Undo,
    /// The text prepared for the rendered preview, while one is shown.
    preview: Option<preview::Prepared>,
    auto_save: autosave::State,
    pending_save: Option<save::PendingSave>,
    pending_write: Option<save::PendingWrite>,
    server_edit_requires_save: bool,
    /// The file is too large to edit: `text` is empty, and this has what is shown.
    large: Option<large_file::LargeFile>,
    /// What happened to the file outside the editor, until the person decides about it.
    outside: Option<watch::Outside>,
}

struct PendingJump {
    range: std::ops::Range<usize>,
    revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Sidebar {
    Project,
    Git,
    Specs,
    Plugins,
    Scratches,
    Reviews,
    Databases,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// The view of the document it was sent for.
    place: ui::editor::Place,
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
#[derive(Default)]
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
    /// When an editor's text last changed by the keyboard or the mouse.
    last_edit: Instant,
    shell: pty::Shell,
    /// The agent's tokens and cost today in the open project.
    usage_today: usage::Usage,
    recipe_library: recipes::Library,
    workspace: Option<Workspace>,
    tabs: Vec<Document>,
    save_writer: save::Writer,
    /// The tab that commands act on: the one in front of the pane with the focus.
    active: Option<usize>,
    /// Which tabs each pane of the editor has.
    panes: panes::Panes,
    /// Where the panes were last drawn.
    pane_rects: Vec<(panes::PaneId, egui::Rect)>,
    /// Counts the switches to a tab, to tell which one was looked at longest ago.
    view_clock: u64,
    recent: Vec<PathBuf>,
    recent_path: Option<PathBuf>,
    logo: Option<egui::TextureHandle>,
    icon_atlas: Option<egui::TextureHandle>,
    /// The panels around the editor, and where they are on screen.
    panels: tool_windows::ToolWindows,
    places: ui::tool_windows::Places,
    /// The name sent with the pending rename request.
    rename_to: String,
    /// Places left by jumps, for ⌘/Ctrl+[ and ⌘/Ctrl+].
    back: Vec<(PathBuf, usize)>,
    forward: Vec<(PathBuf, usize)>,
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
    exclusion_form: exclusions::Form,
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
    watch_host: neruvik_plugin_host::Host,
    watch: watch::Watch,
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
    markdown: egui_commonmark::CommonMarkCache,
    focus_editor: bool,
    /// The egui pass in which the editor that commands act on was last prepared: another
    /// one prepared in the same pass is on screen beside it.
    front_pass: Option<u64>,
    custom_lsp: bool,
    syntax: SyntaxSet,
    themes: ThemeSet,
    closing: Closing,
    search: search::Panel,
    run_editor: Option<runs::Editor>,
    /// The configuration that is chosen but not in the list now.
    wanted_run: Option<runs::Chosen>,
    detection: runs::follow::Detection,
    /// Secrets of deleted targets on their way out of the credential store.
    old_secrets: Vec<Receiver<Result<(), String>>>,
    /// The plugins that provide run targets.
    target_plugins: run_targets::plugins::Registry,
    target_storage: run_targets::Storage,
    /// The run targets of the project, with the values of this computer.
    run_targets: Vec<run_targets::Target>,
    shift_tap: Option<Instant>,
    shift_down: bool,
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

impl App {
    fn new(ctx: &Context, initial: Option<PathBuf>) -> Self {
        // Tests do not depend on what the person set, and do not change it.
        let path = preferences::path().filter(|_| !cfg!(test));
        Self::with_preferences_path(ctx, initial, path)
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
        let target_storage = run_targets::Storage::beside(preferences_path.as_deref());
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
            last_edit: Instant::now(),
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
            panels: tool_windows::ToolWindows::restored(&preferences.tool_windows),
            places: ui::tool_windows::Places::default(),
            rename_to: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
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
            exclusion_form: exclusions::Form::default(),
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
            watch_host: watch::host(),
            watch: watch::Watch::default(),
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
            markdown: egui_commonmark::CommonMarkCache::default(),
            focus_editor: false,
            front_pass: None,
            custom_lsp: false,
            syntax: SyntaxSet::load_defaults_newlines(),
            themes: ThemeSet::load_defaults(),
            closing: Closing::No,
            view_clock: 0,
            panes: panes::Panes::default(),
            pane_rects: Vec::new(),
            search: search::Panel::default(),
            run_editor: None,
            wanted_run: None,
            detection: runs::follow::Detection::default(),
            old_secrets: Vec::new(),
            target_plugins: run_targets::plugins::Registry::default(),
            target_storage,
            run_targets: Vec::new(),
            shift_tap: None,
            shift_down: false,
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
        match runs::launch(&self.launcher(workspace), config, &self.variables(), ctx) {
            Ok(run) => {
                self.execution.start_run(run, &config.name);
                self.panels.show(Dock::Process(Stream::Output));
            }
            Err(error) => self.status = format!("{}: {error}", config.name),
        }
    }

    /// What it takes to run programs of the project in its targets.
    fn launcher(&self, workspace: &Workspace) -> run_targets::Launcher {
        run_targets::Launcher {
            root: workspace.root().to_path_buf(),
            targets: self.run_targets.clone(),
            plugins: self.target_plugins.plugins(),
            secrets: self.target_storage.secrets.clone(),
            typed: run_targets::Typed::new(),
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
        match runs::launch(
            &run_targets::Launcher::local(&root),
            &config,
            &self.variables(),
            ctx,
        ) {
            Ok(run) => {
                self.execution.start_run(run, "");
                self.panels.show(Dock::Process(Stream::Output));
            }
            Err(error) => self.status = format!("make {target}: {error}"),
        }
    }

    /// The view that the keyboard and the commands act on, if a file is open.
    fn editor_view(&self) -> Option<&ui::editor::ViewState> {
        Some(&self.tabs.get(self.active?)?.view)
    }

    fn editor_view_mut(&mut self) -> Option<&mut ui::editor::ViewState> {
        Some(&mut self.tabs.get_mut(self.active?)?.view)
    }

    /// Makes the document of another tab the active one. The view left behind keeps its
    /// caret and folds; what was in progress in it ends.
    fn activate(&mut self, index: usize) {
        if self.active == Some(index) {
            return;
        }
        let keys = self.editor_view_mut().map(ui::editor::ViewState::leave);
        self.active = Some(index);
        if let (Some(keys), Some(view)) = (keys, self.editor_view_mut()) {
            view.carets.take_keys(keys);
        }
        self.reset_suggestions();
    }

    fn reset_suggestions(&mut self) {
        self.reset_popups();
        self.suggest.dismiss();
    }

    /// Close the lists and hints over the editor, leaving the suggestion after the caret.
    fn reset_popups(&mut self) {
        self.dismiss_references();
        self.clear_completions();
        if let Some(view) = self.editor_view_mut() {
            view.hover = None;
        }
        self.queued = None;
        self.code_actions = code_actions::CodeActions::default();
    }

    fn clear_completions(&mut self) {
        if let Some(view) = self.editor_view_mut() {
            view.completion.items.clear();
            view.completion.documented = None;
            view.completion.auto = false;
        }
        self.requests
            .retain(|request| request.operation != Operation::Complete);
    }
}

impl App {
    fn poll(&mut self, ctx: &Context) {
        self.poll_elasticsearch();
        self.poll_elastic_workspace();
        self.poll_http(ctx);
        self.refresh_problems();
        self.poll_database();
        self.poll_frameworks(ctx);
        self.poll_detection(ctx);
        self.poll_runtimes(ctx);
        self.poll_run_editor(ctx);
        self.poll_reviews(ctx);
        self.poll_indexing(ctx);
        self.poll_tree_job(ctx);
        self.poll_exclusions(ctx);
        self.poll_work_job(ctx);
        self.poll_blame(ctx);
        self.poll_language_servers(ctx);
        self.poll_extensions(ctx);
        #[cfg(feature = "marketplace")]
        self.poll_marketplace(ctx);
        self.complete_after_pause(ctx);
        let running = self.execution.active.is_some();
        self.execution.poll();
        if running && self.execution.active.is_none() {
            self.git.wanted = true;
            // It may have installed what the project runs, where nothing is watched.
            self.request_detection(ctx);
        }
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
        self.poll_watch(ctx);
        self.poll_inline();
        self.poll_suggest(ctx);
        self.poll_tests(ctx);
        self.poll_debugger(ctx);
    }

    /// Asks for suggestions once typing has paused.
    fn complete_after_pause(&mut self, ctx: &Context) {
        let delay = Duration::from_millis(300);
        let idle = self.last_edit.elapsed();
        let Some(view) = self
            .editor_view_mut()
            .filter(|view| view.completion.auto && !view.carets.is_multi())
        else {
            return;
        };
        if idle < delay {
            ctx.request_repaint_after(delay.saturating_sub(idle));
            return;
        }
        view.completion.auto = false;
        if !self.completion_is_silenced() {
            self.request(Operation::Complete, ctx, true);
        }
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

    fn insert_completion(&mut self, index: usize) {
        let Some(tab) = self.active.map(|active| &mut self.tabs[active]) else {
            return;
        };
        if index >= tab.view.completion.items.len() {
            return;
        }
        // The rest of the list goes with it, below.
        let item = tab.view.completion.items.swap_remove(index);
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
            if let Some(large) = &mut tab.large {
                if !large.find_next(&self.find.text) {
                    self.status = t!("app.status.no_matches").into_owned();
                }
                return;
            }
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
            || self.runs_dirty()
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
        self.execution.end();
        self.tests.end();
        self.target_plugins.stop();
        self.elastic_host.stop();
        self.watch_host.stop();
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
        self.hide_left_panels(ctx);
        self.bottom_bar(root);
        self.rail(root);
        self.right_rail(root);
        let filled = self.edge_panels(root);
        let center = root.available_rect_before_wrap();
        if filled {
            self.tool_rect = None;
        } else {
            self.workbench(root);
        }
        self.covering_panels(ctx, center);
        self.dialogs(ctx);
        self.editing_dialogs(ctx);
        self.project_search(ctx);
        self.shelves_window(ctx);
        self.proposal_window(ctx);
        self.trace_window(ctx);
        self.review_window(ctx);
        self.commit_window(ctx);
        self.prune_tools();
        if self.tool.is_some_and(|tool| {
            !matches!(
                tool,
                tools::Tool::Elasticsearch
                    | tools::Tool::Agent
                    | tools::Tool::Settings
                    | tools::Tool::Runs
                    | tools::Tool::Compare
                    | tools::Tool::Diff
            )
        }) && self.tool_rect.is_none()
            && !(self.panels.is_open(tool_windows::Edge::Bottom) && self.panels.maximized)
        {
            ctx.request_repaint();
        }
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
