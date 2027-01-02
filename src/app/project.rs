//! Opening, indexing, closing and restoring a project, and the list of recent ones.

use crate::exclusions::{Form, Found};
use crate::leaving::Way;
use crate::tool_windows::Panel;
use crate::workspace::RunConfig;
use crate::{
    App, Closing, Dock, Document, Execution, Project, Session, Settings, Tree, Workspace, agent,
    elastic_workspace, elasticsearch, execution, extension_host, git, http, recipes, review, runs,
    search, specs, tasks, testing, trace, trust, usage, watch, welcome, workspace, worktree,
};
use egui::Context;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
};

/// What reading the project gives. The branch comes with the Git status, so the tree never
/// waits for a git command.
pub(crate) struct Indexed {
    files: Vec<PathBuf>,
    tree: Tree,
    /// The contents of the excluded directories that have been read.
    excluded_contents: BTreeMap<PathBuf, neruvik::Scan>,
    exclusions: Found,
}

pub(crate) type Indexing = Receiver<io::Result<Indexed>>;

impl Workspace {
    pub(crate) fn root(&self) -> &Path {
        self.project.root()
    }

    /// Read the project again. The excluded directories keep what was read from them.
    pub(crate) fn refresh(&mut self, ctx: &Context) {
        self.refresh_reading(ctx, Vec::new());
    }

    /// Read the project again because the person asked for it: the excluded directories that
    /// were opened are read again too, and so is `also`, if it is inside one.
    pub(crate) fn refresh_forced(&mut self, ctx: &Context, also: Option<&Path>) {
        let mut again: Vec<PathBuf> = self.excluded_contents.keys().cloned().collect();
        if let Some(inside) = also
            && let Some(excluded) = self.settings.exclusions().outermost(inside)
            && self.tree.has_directory(excluded)
            && !again.iter().any(|directory| directory == excluded)
        {
            again.push(excluded.to_path_buf());
        }
        self.refresh_reading(ctx, again);
    }

    fn refresh_reading(&mut self, ctx: &Context, again: Vec<PathBuf>) {
        let (sender, receiver) = mpsc::channel();
        let root = self.root().to_path_buf();
        let excluded = self.settings.exclusions();
        // What stays: the contents of directories that are still excluded.
        let mut kept = self.excluded_contents.clone();
        kept.retain(|directory, _| excluded.names(directory));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = Project::open(&root).and_then(|project| {
                let scan = project.scan(&excluded)?;
                for directory in again.iter().filter(|directory| excluded.names(directory)) {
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
                for file in &scan.excluded_files {
                    tree.insert_excluded(file);
                }
                for (directory, contents) in &kept {
                    tree.insert_contents(directory, contents);
                }
                Ok(Indexed {
                    exclusions: Found::new(project.root(), &excluded, &scan),
                    files: scan.files,
                    tree,
                    excluded_contents: kept,
                })
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.indexing = Some(receiver);
    }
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
pub(crate) fn read_recent(path: Option<&Path>) -> Vec<PathBuf> {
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

/// How the background tasks were taken over from the old name of the project's own folder, when it
/// had one.
type Moved = Option<Result<(), String>>;

/// Reads what a project keeps in its folder. Nothing is written: the person may still stay in the
/// project that is open.
fn look_at_project(path: &Path) -> io::Result<(PathBuf, Settings, Session)> {
    let (root, folder) = Project::look(path)?;
    let settings = read_named(&root, &folder.join("config.json"))?;
    let path = folder.join("session.json");
    let mut session: Session = read_named(&root, &path)?;
    if session.agent.is_none() && path.exists() {
        // The agent was always open before this was kept.
        session.agent = Some(true);
    }
    Ok((root, settings, session))
}

/// Reads a file of the project. The error names it and, when its text is wrong, the place in it.
fn read_named<T: Default + serde::de::DeserializeOwned>(root: &Path, path: &Path) -> io::Result<T> {
    workspace::read_json(path).map_err(|error| {
        let file = path.strip_prefix(root).unwrap_or(path);
        let file = file.to_string_lossy().replace('\\', "/");
        let wrong = error.get_ref().and_then(|inner| inner.downcast_ref());
        let message = if let Some(wrong) = wrong {
            let wrong: &serde_json::Error = wrong;
            let (line, column) = (wrong.line(), wrong.column());
            let reason = wrong.to_string();
            let place = format!(" at line {line} column {column}");
            let reason = reason.strip_suffix(&place).unwrap_or(&reason);
            t!(
                "app.error.file_place",
                file = file,
                line = line,
                column = column,
                reason = reason
            )
        } else {
            t!("app.error.file", file = file, reason = error)
        };
        io::Error::new(error.kind(), message.into_owned())
    })
}

/// Prepares the folder of a project that the person opens.
fn enter_project(root: &Path, settings: &Settings) -> io::Result<(Project, Moved)> {
    let project = Project::open(root)?;
    let moved = project
        .moved_legacy_folder()
        .then(|| worktree::reattach_moved(project.root()));
    let settings_path = project.root().join(".neruvik/config.json");
    if !settings_path.exists() {
        workspace::write_json(&settings_path, settings)?;
    }
    Ok((project, moved))
}

impl App {
    /// Open what Neruvik was started with: a folder as a project, a file on its own.
    pub(crate) fn open_argument(&mut self, path: &Path, ctx: &Context) {
        if path.is_dir() {
            self.open_project(path, ctx);
        } else {
            self.open_single(path);
        }
    }

    fn reset_project(&mut self) {
        self.exclusion_form = Form::default();
        // Before anything else: tests and runs of this project end, and nobody waits for them.
        self.leave_programs();
        if matches!(self.closing, Closing::Files { .. } | Closing::Project(_)) {
            self.closing = Closing::No;
        }
        self.recipe_library = recipes::Library::default();
        self.tabs.clear();
        self.active = None;
        self.panes = crate::panes::Panes::default();
        self.clients.clear();
        #[cfg(feature = "marketplace")]
        self.reset_marketplace_project();
        self.extensions = self.installed_extensions();
        self.failed_servers.clear();
        self.server_crashes.clear();
        self.custom_lsp = false;
        self.requests.clear();
        self.queued = None;
        self.diagnostics.clear();
        self.usages.clear();
        self.references = None;
        self.last_edit = std::time::Instant::now();
        self.execution = Execution::default();
        self.tests = testing::Explorer::default();
        self.agent_job = None;
        self.command_line.clear();
        self.command_history = execution::History::default();
        self.run_panel = crate::ui::RunPanel::default();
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
        self.wanted_run = None;
        self.detection = runs::follow::Detection::default();
        self.elastic_host.close_project();
        self.elastic = elasticsearch::Panel::default();
        self.elastic_workspace = elastic_workspace::Panel::default();
        self.git = git::Panel::default();
        // The output is gone.
        let kept = |chip: &agent::Chip| matches!(chip, agent::Chip::File(_));
        self.agent_chips.retain(kept);
        self.views = agent::Views::default();
        self.specs = specs::Panel::new();
        self.reviews = review::Panel::default();
        // The program of the project before ends with its session.
        self.debugger = crate::debugger::Debugger::default();
        self.debugger_host.close_project();
        self.http_host.close_project();
        self.framework_host.close_project();
        self.target_plugins.close_project();
        self.debug_plugins.close_project();
        self.run_targets.clear();
        self.watch_host.close_project();
        self.watch = watch::Watch::default();
        self.http = http::Panel::default();
        self.db.reset();
        self.trace = trace::Trace::default();
        self.proposal = None;
        self.proposal_open = false;
        self.commit_view = None;
        self.prune_tools();
    }

    /// Whether files, run configurations or tables have unsaved changes, which leaving the project would
    /// lose. Then the status bar says so.
    fn keeps_unsaved(&mut self, message: &str) -> bool {
        let runs = self.runs_dirty();
        let table =
            self.tools.iter().copied().find(
                |tool| matches!(tool, crate::tools::Tool::Table(id) if self.table_dirty(*id)),
            );
        if !runs && table.is_none() && !self.tabs.iter().any(Document::dirty) {
            return false;
        }
        if let Some(table) = table {
            self.show_tool(table);
        }
        if runs {
            self.show_tool(crate::tools::Tool::Runs);
        }
        message.clone_into(&mut self.status);
        true
    }

    /// Closes the project. While something runs in it, asks first.
    pub(crate) fn close_project(&mut self) {
        self.leave_project(false);
    }

    fn leave_project(&mut self, sure: bool) {
        if self.workspace.is_none() {
            return;
        }
        if self.tabs.iter().any(Document::saving) {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if self.keeps_unsaved(&t!("app.status.save_before_close")) {
            return;
        }
        if !sure && self.asks_about_programs(Way::Close) {
            return;
        }
        self.persist_session();
        self.reset_project();
        self.workspace = None;
        self.panels.hide_bottom();
        self.palette.open = false;
        self.status.clear();
        self.welcome = welcome::Screen::default();
    }

    /// Whether something runs. Then the window asks whether to end it and go this way.
    fn asks_about_programs(&mut self, way: Way) -> bool {
        let asks = !self.going().is_empty();
        if asks {
            self.closing = Closing::Project(way);
        }
        asks
    }

    /// Leaves the project after the person agreed that what runs in it ends.
    pub(crate) fn go_way(&mut self, way: Way, ctx: &Context) {
        self.closing = Closing::No;
        match way {
            Way::Close => self.leave_project(true),
            Way::Open(path) => self.switch_project(&path, true, ctx),
        }
    }

    pub(crate) fn open_single_recent(&mut self, ctx: &Context) {
        if let [only] = self.recent.as_slice()
            && only.is_dir()
        {
            let path = only.clone();
            self.open_project(&path, ctx);
        }
    }

    /// Applies the switches of the bundled plugins.
    pub(crate) fn configure_plugins(&mut self) {
        let disabled = &self.preferences.disabled_plugins;
        self.target_plugins.configure(disabled);
        self.debug_plugins.configure(disabled);
        let http = neruvik_http::transport::PLUGIN_ID;
        let on = !disabled.iter().any(|id| id == http);
        if on == (self.http_host.status() == neruvik_plugin_host::Status::Disabled) {
            self.http_host.set_enabled(on);
        }
    }

    /// The extensions that the person installed from files, all of them stopped.
    pub(crate) fn installed_extensions(&self) -> extension_host::Extensions {
        let preferences = self.preferences_path.as_deref();
        extension_host::Extensions::load(preferences.map(|path| path.with_file_name("extensions")))
    }

    pub(crate) fn start_framework_discovery(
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

    /// Opens a project in place of the open one. While something runs in that, asks first.
    pub(crate) fn open_project(&mut self, path: &Path, ctx: &Context) {
        self.switch_project(path, false, ctx);
    }

    fn switch_project(&mut self, path: &Path, sure: bool, ctx: &Context) {
        if self.closing == Closing::Ending {
            return;
        }
        if self.saving_files() {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if self.keeps_unsaved(&t!("app.status.save_before_switch")) {
            return;
        }
        if self.tasks.running() > 0 {
            self.status = t!("app.status.tasks_running").into_owned();
            return;
        }
        let (root, settings, session) = match look_at_project(path) {
            Ok(found) => found,
            Err(error) => {
                self.status = t!("app.status.open_failed", error = error).into_owned();
                return;
            }
        };
        if !sure && self.asks_about_programs(Way::Open(path.to_path_buf())) {
            return;
        }
        // Before anything is closed: its folder may refuse to be written.
        let (project, moved) = match enter_project(&root, &settings) {
            Ok(entered) => entered,
            Err(error) => {
                self.status = t!("app.status.open_failed", error = error).into_owned();
                return;
            }
        };
        self.make = None;
        self.http.collection = None;
        self.runtimes.clear();
        self.reset_project();
        self.configure_plugins();
        #[cfg(feature = "marketplace")]
        self.enable_engines();
        self.first_panels(session.agent == Some(true));
        self.status = match moved {
            None => String::new(),
            Some(Ok(())) => t!("app.status.kern_moved").into_owned(),
            Some(Err(error)) => t!("app.status.kern_moved_tasks", error = error).into_owned(),
        };
        let root = project.root().to_path_buf();
        self.usage_today = usage::load_today(&root);
        self.tasks = tasks::Board::load(&root);
        let framework_probe = self.start_framework_discovery(&root, ctx);
        // Once on this thread, so that the project opens with its configurations. Later the
        // files are read on another one.
        let detected = runs::detected(&root, &[], &self.preferences.disabled_plugins);
        let listed = runs::compose(
            &settings.run_configurations,
            &detected,
            &settings.hidden_runs,
        );
        self.run_targets = self.target_storage.load(&root, &settings.run_targets);
        let trust = trust::load(trust::path().as_deref(), &root);
        let mut opened = Workspace {
            project,
            settings,
            trust,
            claude_settings: trust::has_claude_settings(&root),
            plugins: Vec::new(),
            framework_probe: Some(framework_probe),
            runs: listed,
            detected,
            files: Vec::new(),
            tree: Tree::default(),
            indexing: None,
            branch: None,
            excluded_contents: BTreeMap::new(),
            exclusions: Found::default(),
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
        self.tests = testing::Explorer::new(session.tests.clone());
        self.restore_choice(&session, &opened.runs);
        self.workspace = Some(opened);
        self.start_watch(ctx);
        self.load_map();
        self.command_history = execution::History::from_entries(session.terminal_history);
        self.run_panel.memory = session.programs;
        self.reviews.memory = session.reviews;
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
        if let Some(layout) = session.panes {
            self.restore_panes(layout);
        }
        self.remember_recent(root);
    }

    /// The panels that a project opens with: the agent only if it was open in it before.
    fn first_panels(&mut self, agent: bool) {
        self.panels.show_at_bottom(Dock::Terminal);
        if agent {
            self.panels.show(Panel::Agent);
        } else {
            self.panels.hide(Panel::Agent);
        }
    }

    /// Chooses the configuration that was chosen when the project was closed.
    fn restore_choice(&mut self, session: &Session, list: &[RunConfig]) {
        let chosen = session.run.clone().map(|name| runs::Chosen {
            name,
            detected: session.run_detected.clone(),
        });
        let found = chosen.as_ref().and_then(|chosen| chosen.position(list));
        self.task = found.unwrap_or(0);
        // A framework or a script may turn up later.
        self.wanted_run = chosen.filter(|_| found.is_none());
    }

    /// Puts the project first in the list of recent ones.
    fn remember_recent(&mut self, root: PathBuf) {
        // A project in a temporary folder is not worth coming back to: one already in the
        // list goes, and this one is not added.
        self.recent.retain(|p| p != &root);
        if !is_temporary(&root, &std::env::temp_dir()) {
            self.recent.insert(0, root);
            self.recent.truncate(20);
        }
        self.save_recent();
    }

    pub(crate) fn persist_session(&mut self) {
        if let Some(workspace) = &self.workspace {
            let chosen = self.wanted_run.clone().or_else(|| {
                let config = workspace.runs.get(self.task)?;
                Some(runs::Chosen::of(config))
            });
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
                panes: self.panes.saved(|path| {
                    self.tabs
                        .iter()
                        .any(|tab| tab.relative == path && !tab.external())
                }),
                environment: Some(self.environment.clone()),
                http_environments: self.http.choices.clone(),
                run: chosen.as_ref().map(|chosen| chosen.name.clone()),
                run_detected: chosen.and_then(|chosen| chosen.detected),
                tests: self.tests.choice.clone(),
                agent: Some(
                    self.panels.shows(Panel::Agent)
                        || self.tools.contains(&crate::tools::Tool::Agent),
                ),
                terminal_history: self.command_history.entries().to_vec(),
                programs: self.run_panel.memory.clone(),
                reviews: self.reviews.memory.clone(),
            };
            if let Err(error) =
                workspace::write_json(&workspace.root().join(".neruvik/session.json"), &session)
            {
                self.status = format!("Zapis sesji: {error}");
            }
        }
    }

    pub(crate) fn pick_project(&mut self, ctx: &Context) {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            self.open_project(&path, ctx);
        }
    }

    /// Take the file index once the background walk of the project finishes.
    pub(crate) fn poll_indexing(&mut self, ctx: &Context) {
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
            Ok(indexed) => {
                workspace.files = indexed.files;
                workspace.tree = indexed.tree;
                workspace.excluded_contents = indexed.excluded_contents;
                workspace.exclusions = indexed.exclusions;
                self.git.wanted = true;
                self.make = None;
                self.http.collection = None;
                self.request_detection(ctx);
                if self.search.open || self.panels.shows(crate::Dock::Search) {
                    self.restart_search(ctx);
                }
            }
            Err(error) => self.status = t!("app.status.index_failed", error = error).into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_agent_is_hidden_in_a_new_project_and_kept_as_it_was_later() -> io::Result<()> {
        let (new, old) = (tempfile::tempdir()?, tempfile::tempdir()?);
        // One that was closed by a version that always had the agent open.
        fs::create_dir_all(old.path().join(".neruvik"))?;
        fs::write(old.path().join(".neruvik/session.json"), "{}")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.preferences_path = None;
        editor.language_servers = false;
        editor.open_project(old.path(), &ctx);
        assert!(editor.panels.shows(Panel::Agent));
        editor.open_project(new.path(), &ctx);
        assert!(!editor.panels.shows(Panel::Agent));
        for open in [true, false] {
            if open {
                editor.panels.show(Panel::Agent);
            } else {
                editor.panels.hide(Panel::Agent);
            }
            editor.persist_session();
            let mut again = App::new(&ctx, None);
            again.recent_path = None;
            again.preferences_path = None;
            again.language_servers = false;
            again.open_project(new.path(), &ctx);
            assert_eq!(again.panels.shows(Panel::Agent), open);
        }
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
