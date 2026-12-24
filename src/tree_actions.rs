//! What the project tree's menu does to the project: create, rename, cut, copy and paste
//! entries, show them in the file manager, mark them as excluded, and read the
//! project again. Every operation on the disk runs on a worker thread, so a large copy or a
//! slow disk never stops the interface from drawing; the interface only starts the work and
//! later takes its outcome. Open tabs follow the entries that move.

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
};

use crate::http::system;
use crate::shortcuts::{CommandId, Focus, tree};
use crate::tree_ops::{self, PathStyle};
use crate::ui::tree_menu::{Clipboard, Edit, EditKind, MenuAction, name_error};
use crate::workspace::Settings;
use crate::{App, Context, workspace};

/// The explanation of why an operation on the tree failed.
fn failure(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => t!("tree.error.exists").into_owned(),
        _ => error.to_string(),
    }
}

/// A change to the disk, with everything the worker needs so it never reads the app.
enum Work {
    Create {
        parent: PathBuf,
        name: String,
        directory: bool,
    },
    Rename {
        path: PathBuf,
        name: String,
    },
    Paste {
        paths: Vec<PathBuf>,
        into: PathBuf,
        cut: bool,
    },
    Delete(PathBuf, tree_ops::Disposal),
    SaveExcluded(Box<Settings>),
    /// Read what is in an excluded directory.
    Load(PathBuf),
    Reveal(PathBuf),
}

/// What a worker did, for the interface to apply.
#[derive(Default)]
struct Outcome {
    /// Entries that moved, as (old, new) paths from the project root.
    moved: Vec<(PathBuf, PathBuf)>,
    /// What was read from an excluded directory.
    loaded: Option<(PathBuf, neruvik::Scan)>,
    /// Entries that no longer exist, as paths from the project root.
    removed: Vec<PathBuf>,
    /// A file to open: the one just created.
    open: Option<PathBuf>,
    /// Why the work failed, if it did.
    error: Option<String>,
    /// The tree has to be read again.
    refresh: bool,
}

/// The one operation on the disk that is running, and what to restore if it fails.
pub(crate) struct Job {
    receiver: Receiver<Outcome>,
    /// The name being typed, put back with the reason when the work fails.
    edit: Option<Edit>,
    /// What a failure says first, such as "Paste failed".
    context: Option<&'static str>,
}

fn relative(root: &Path, full: &Path) -> Option<PathBuf> {
    full.strip_prefix(root).ok().map(Path::to_path_buf)
}

fn run(root: &Path, work: Work) -> Outcome {
    let mut outcome = Outcome::default();
    let result: io::Result<()> = match work {
        Work::Create {
            parent,
            name,
            directory,
        } => tree_ops::create(&root.join(&parent), &name, directory).map(|_| {
            outcome.refresh = true;
            if !directory {
                outcome.open = Some(parent.join(&name));
            }
        }),
        Work::Rename { path, name } => tree_ops::rename(&root.join(&path), &name).map(|_| {
            outcome.refresh = true;
            outcome
                .moved
                .push((path.clone(), path.with_file_name(&name)));
        }),
        Work::Paste { paths, into, cut } => paste(root, &paths, &into, cut, &mut outcome),
        Work::Delete(path, disposal) => tree_ops::discard(&root.join(&path), &disposal).map(|()| {
            outcome.refresh = true;
            outcome.removed.push(path);
        }),
        Work::Load(path) => {
            let read =
                neruvik::Project::open(root).and_then(|project| project.scan_directory(&path));
            // Even a failed reading counts, or the tree would ask for it again every frame.
            let (scan, result) = match read {
                Ok(scan) => (scan, Ok(())),
                Err(error) => (neruvik::Scan::default(), Err(error)),
            };
            outcome.loaded = Some((path, scan));
            result
        }
        Work::SaveExcluded(settings) => {
            outcome.refresh = true;
            workspace::write_json(&root.join(".neruvik/config.json"), &settings)
        }
        Work::Reveal(path) => {
            if path.is_dir() {
                system::open(&path)
            } else {
                system::reveal(&path)
            }
        }
    };
    if let Err(error) = result {
        outcome.error = Some(failure(&error));
        // What did change before the failure still needs reading.
        outcome.refresh = outcome.loaded.is_none();
    }
    outcome
}

fn paste(
    root: &Path,
    paths: &[PathBuf],
    into: &Path,
    cut: bool,
    outcome: &mut Outcome,
) -> io::Result<()> {
    let directory = root.join(into);
    for path in paths {
        let from = root.join(path);
        if cut {
            let target = tree_ops::move_into(&from, &directory)?;
            if let Some(new) = relative(root, &target) {
                outcome.moved.push((path.clone(), new));
            }
        } else {
            tree_ops::copy_into(&from, &directory)?;
        }
        outcome.refresh = true;
    }
    Ok(())
}

impl App {
    /// Whether a change to the disk is still running.
    pub(crate) fn tree_busy(&self) -> bool {
        self.tree_job.is_some()
    }

    pub(crate) fn tree_action(&mut self, action: MenuAction, ctx: &Context) {
        // One change at a time keeps what the tree shows in step with the disk.
        let changes = !matches!(
            action,
            MenuAction::Cut(_)
                | MenuAction::Copy(_)
                | MenuAction::CopyPath(..)
                | MenuAction::Reload(_)
                | MenuAction::Cancel
                | MenuAction::Delete { .. }
        );
        if changes && self.tree_busy() {
            return;
        }
        match action {
            MenuAction::New { parent, directory } => {
                self.tree_state.edit = Some(Edit::new(
                    EditKind::New { parent, directory },
                    String::new(),
                ));
            }
            MenuAction::Cut(path) => self.set_clipboard(path, true),
            MenuAction::Copy(path) => self.set_clipboard(path, false),
            MenuAction::CopyPath(path, style) => self.copy_path(&path, style, ctx),
            MenuAction::Paste(into) => self.paste(into, ctx),
            MenuAction::Move { path, into } => self.move_entry(path, into, ctx),
            MenuAction::Rename(path) => {
                let name = crate::name(&path);
                self.tree_state.edit = Some(Edit::new(EditKind::Rename(path), name));
            }
            MenuAction::Delete { path, directory } => {
                self.tree_state.confirm_delete = Some((path, directory));
            }
            MenuAction::ConfirmDelete(path) => self.delete(path, ctx),
            MenuAction::Reveal(path) => self.reveal(&path, ctx),
            MenuAction::Reload(path) => self.reload_forced(&path, ctx),
            MenuAction::LoadExcluded(path) => self.load_excluded(path, ctx),
            MenuAction::SetExcluded(path, excluded) => self.set_excluded(&path, excluded, ctx),
            MenuAction::ShowExclusions => {
                self.open_preferences(crate::preferences::Page::Exclusions);
            }
            MenuAction::Commit => self.commit_name(ctx),
            MenuAction::Cancel => {
                self.tree_state.edit = None;
                self.tree_state.confirm_delete = None;
            }
        }
    }

    /// Decide who has the keyboard from where the pointer last pressed: a press in the
    /// project tree gives it to the tree, and one anywhere else, or the editor taking the
    /// keyboard, gives it back. A text field in a panel does not change it.
    pub(crate) fn track_focus(&mut self, ctx: &Context) {
        let editor = self.editor_focused(ctx);
        if editor && !self.editor_was_focused {
            self.focus = Focus::Editor;
        }
        self.editor_was_focused = editor;
        let pressed = ctx.input(|input| {
            input
                .pointer
                .any_pressed()
                .then(|| input.pointer.interact_pos())
                .flatten()
        });
        // Pressing a button of the delete dialog hands the keyboard back to the tree after it.
        let pressed = pressed.filter(|_| self.tree_state.confirm_delete.is_none());
        if let Some(position) = pressed {
            let in_tree = self.panels.shows(crate::Sidebar::Project)
                && self
                    .tree_state
                    .area
                    .is_some_and(|area| area.contains(position));
            self.focus = if in_tree { Focus::Tree } else { Focus::Editor };
        }
    }

    /// Route the shortcuts of the project tree, when it has the focus.
    pub(crate) fn tree_shortcuts(&mut self, ctx: &Context) {
        self.track_focus(ctx);
        let busy_with_text = self.tree_state.edit.is_some()
            || self.tree_state.confirm_delete.is_some()
            || ctx.egui_wants_keyboard_input();
        if self.focus != Focus::Tree
            || !self.panels.shows(crate::Sidebar::Project)
            || busy_with_text
        {
            return;
        }
        let registry = &self.shortcut_registry;
        let Some(command) = ctx.input_mut(|input| registry.route(Focus::Tree, input)) else {
            return;
        };
        self.tree_command(&command, ctx);
    }

    fn tree_command(&mut self, command: &CommandId, ctx: &Context) {
        if *command == tree::LEFT || *command == tree::RIGHT {
            self.tree_state.step_sideways(*command == tree::RIGHT);
            return;
        }
        if *command == tree::UP || *command == tree::DOWN {
            self.tree_state
                .move_selection(if *command == tree::UP { -1 } else { 1 });
            return;
        }
        let selected = self
            .tree_state
            .selection()
            .map(|(path, directory)| (path.to_path_buf(), directory));
        let action = if *command == tree::PASTE {
            // Into the selected directory, beside the selected file, or into the project.
            let into = selected.as_ref().map_or_default(|(path, directory)| {
                if *directory {
                    path.clone()
                } else {
                    path.parent().map_or_default(Path::to_path_buf)
                }
            });
            self.tree_state
                .clipboard
                .is_some()
                .then_some(MenuAction::Paste(into))
        } else {
            selected.and_then(|(path, directory)| match () {
                () if *command == tree::RENAME => Some(MenuAction::Rename(path)),
                () if *command == tree::DELETE => Some(MenuAction::Delete { path, directory }),
                () if *command == tree::COPY => Some(MenuAction::Copy(path)),
                () if *command == tree::CUT => Some(MenuAction::Cut(path)),
                () => None,
            })
        };
        if let Some(action) = action {
            self.tree_action(action, ctx);
        }
    }

    fn set_clipboard(&mut self, path: PathBuf, cut: bool) {
        self.tree_state.clipboard = Some(Clipboard {
            paths: vec![path],
            cut,
        });
    }

    fn copy_path(&mut self, path: &Path, style: PathStyle, ctx: &Context) {
        if let Some(workspace) = &self.workspace {
            ctx.copy_text(tree_ops::path_text(workspace.root(), path, style));
        }
    }

    /// Start `work` on a worker thread.
    fn start(
        &mut self,
        work: Work,
        ctx: &Context,
        edit: Option<Edit>,
        context: Option<&'static str>,
    ) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(run(&root, work));
            ctx.request_repaint();
        });
        self.tree_job = Some(Job {
            receiver,
            edit,
            context,
        });
    }

    pub(crate) fn reveal(&mut self, path: &Path, ctx: &Context) {
        if let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) {
            self.start(
                Work::Reveal(root.join(path)),
                ctx,
                None,
                Some("open_failed"),
            );
        }
    }

    /// Read the directory tree again, so entries created outside Neruvik show up.
    pub(crate) fn reload_project(&mut self, ctx: &Context) {
        if let Some(workspace) = &mut self.workspace {
            workspace.refresh(ctx);
        }
    }

    /// Read the project from the disk because the person asked, excluded directories included.
    fn reload_forced(&mut self, path: &Path, ctx: &Context) {
        if let Some(workspace) = &mut self.workspace {
            workspace.refresh_forced(ctx, Some(path));
        }
    }

    fn load_excluded(&mut self, path: PathBuf, ctx: &Context) {
        // Asked for again on the next frame if another operation is running now.
        if self.tree_busy() {
            return;
        }
        self.tree_state.loading.insert(path.clone());
        self.start(Work::Load(path), ctx, None, Some("load_failed"));
    }

    /// Save the exclusions with the project's settings, and read the project again.
    pub(crate) fn save_exclusions(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let settings = workspace.settings.clone();
        self.start(
            Work::SaveExcluded(Box::new(settings)),
            ctx,
            None,
            Some("exclude_failed"),
        );
    }

    /// Whether a tab of an entry that is about to move holds work that would be lost.
    fn tabs_block(&mut self, path: &Path) -> bool {
        let busy = self.tabs.iter().any(|tab| {
            tab.relative.starts_with(path)
                && (tab.dirty() || tab.saving() || tab.pending_save.is_some())
        });
        if busy {
            self.status = t!("tree.status.unsaved").into_owned();
        }
        busy
    }

    /// Open the tabs of what moved from `old` to `new` again under their new paths.
    pub(crate) fn follow_move(&mut self, old: &Path, new: &Path) {
        let affected: Vec<usize> = (0..self.tabs.len())
            .filter(|index| self.tabs[*index].relative.starts_with(old))
            .collect();
        if affected.is_empty() {
            return;
        }
        let retarget = |relative: &Path| match relative.strip_prefix(old) {
            Ok(rest) if rest.as_os_str().is_empty() => new.to_path_buf(),
            Ok(rest) => new.join(rest),
            Err(_) => relative.to_path_buf(),
        };
        let active = self
            .active
            .map(|index| retarget(&self.tabs[index].relative));
        let moved: Vec<PathBuf> = affected
            .iter()
            .map(|index| retarget(&self.tabs[*index].relative))
            .collect();
        self.sync_panes();
        let mut panes = self.panes.clone();
        panes.rename(retarget);
        for index in affected.into_iter().rev() {
            self.remove_file_tab(index);
        }
        for path in &moved {
            self.load_tab(path);
        }
        // Each pane has the tabs it had, under their new paths.
        self.panes = panes;
        self.active = self.panes.front().and_then(|path| self.tab_of(path));
        if let Some(index) =
            active.and_then(|path| self.tabs.iter().position(|tab| tab.relative == path))
        {
            self.select(index);
        }
        self.persist_session();
    }

    fn delete(&mut self, path: PathBuf, ctx: &Context) {
        self.tree_state.confirm_delete = None;
        let unsaved = self.tabs.iter().any(|tab| {
            tab.relative.starts_with(&path)
                && (tab.dirty() || tab.saving() || tab.pending_save.is_some())
        });
        if unsaved {
            self.status = t!("tree.status.unsaved_delete").into_owned();
            return;
        }
        let disposal = self.tree_state.disposal.clone();
        self.start(
            Work::Delete(path, disposal),
            ctx,
            None,
            Some("delete_failed"),
        );
    }

    /// Close the tabs of what was deleted, and forget it on the tree's clipboard.
    fn forget(&mut self, removed: &Path) {
        if self
            .tree_state
            .selected
            .as_deref()
            .is_some_and(|path| path.starts_with(removed))
        {
            self.tree_state.selected = None;
        }
        for index in (0..self.tabs.len()).rev() {
            if self.tabs[index].relative.starts_with(removed) {
                self.remove_file_tab(index);
            }
        }
        if let Some(clipboard) = &mut self.tree_state.clipboard {
            clipboard.paths.retain(|path| !path.starts_with(removed));
        }
        if self
            .tree_state
            .clipboard
            .as_ref()
            .is_some_and(|clipboard| clipboard.paths.is_empty())
        {
            self.tree_state.clipboard = None;
        }
        self.persist_session();
    }

    /// Move one entry into a directory, which is what dropping it there asks for.
    fn move_entry(&mut self, path: PathBuf, into: PathBuf, ctx: &Context) {
        if self.tabs_block(&path) {
            return;
        }
        let work = Work::Paste {
            paths: vec![path],
            into,
            cut: true,
        };
        self.start(work, ctx, None, Some("paste_failed"));
    }

    fn paste(&mut self, into: PathBuf, ctx: &Context) {
        let Some(clipboard) = self.tree_state.clipboard.take() else {
            return;
        };
        if clipboard.cut && clipboard.paths.iter().any(|path| self.tabs_block(path)) {
            self.tree_state.clipboard = Some(clipboard);
            return;
        }
        let work = Work::Paste {
            paths: clipboard.paths.clone(),
            into,
            cut: clipboard.cut,
        };
        // A copy can be pasted again; what was cut moves.
        if !clipboard.cut {
            self.tree_state.clipboard = Some(clipboard);
        }
        self.start(work, ctx, None, Some("paste_failed"));
    }

    /// Apply the name typed in the tree. A name that cannot be used keeps the field open
    /// and says why.
    fn commit_name(&mut self, ctx: &Context) {
        let Some(mut edit) = self.tree_state.edit.take() else {
            return;
        };
        let name = edit.text.trim().to_owned();
        if let Err(error) = tree_ops::validate_name(&name) {
            edit.error = Some(name_error(error));
            edit.fresh = true;
            self.tree_state.edit = Some(edit);
            return;
        }
        let work = match &edit.kind {
            EditKind::New { parent, directory } => Work::Create {
                parent: parent.clone(),
                name,
                directory: *directory,
            },
            EditKind::Rename(path) => {
                if self.tabs_block(path) {
                    return;
                }
                Work::Rename {
                    path: path.clone(),
                    name,
                }
            }
        };
        self.start(work, ctx, Some(edit), None);
    }

    /// Take what a worker did, once it is done.
    pub(crate) fn poll_tree_job(&mut self, ctx: &Context) {
        let Some(job) = &self.tree_job else {
            return;
        };
        let Ok(outcome) = job.receiver.try_recv() else {
            return;
        };
        let Some(job) = self.tree_job.take() else {
            return;
        };
        for (old, new) in &outcome.moved {
            self.tree_state.follow(old, new);
            self.follow_move(old, new);
        }
        if let Some((directory, scan)) = outcome.loaded {
            self.tree_state.loading.remove(&directory);
            if let Some(workspace) = &mut self.workspace {
                workspace.tree.insert_contents(&directory, &scan);
                workspace.excluded_contents.insert(directory, scan);
            }
        }
        for path in &outcome.removed {
            self.forget(path);
        }
        if let Some(path) = &outcome.open {
            self.open_tab(path);
        }
        if let Some(error) = outcome.error {
            match job.edit {
                // The name stays in its field, with the reason beside it.
                Some(mut edit) => {
                    edit.error = Some(error);
                    edit.fresh = true;
                    self.tree_state.edit = Some(edit);
                }
                None => self.status = failure_status(job.context, &error),
            }
        }
        if outcome.refresh {
            self.reload_project(ctx);
        }
    }
}

fn failure_status(context: Option<&'static str>, error: &str) -> String {
    match context {
        Some("paste_failed") => t!("tree.status.paste_failed", error = error).into_owned(),
        Some("open_failed") => t!("tree.status.open_failed", error = error).into_owned(),
        Some("delete_failed") => t!("tree.status.delete_failed", error = error).into_owned(),
        Some("load_failed") => t!("tree.status.load_failed", error = error).into_owned(),
        Some("exclude_failed") => t!("tree.status.exclude_failed", error = error).into_owned(),
        _ => error.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use super::*;
    use crate::exclusions::{Change, Exclusion, Kind};
    use crate::tree_ops::PathStyle;

    /// An app with a project holding `src/lib.rs`, `src/ui/mod.rs` and `README.md`.
    fn project() -> (tempfile::TempDir, App, Context) {
        let dir = tempfile::tempdir().expect("temporary project");
        fs::create_dir_all(dir.path().join("src/ui")).expect("directories");
        for (path, text) in [
            ("src/lib.rs", "pub fn a() {}"),
            ("src/ui/mod.rs", "mod x;"),
            ("README.md", "# readme"),
        ] {
            fs::write(dir.path().join(path), text).expect("file");
        }
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.tree_state.disposal =
            tree_ops::Disposal::Folder(dir.path().join(".neruvik").join("trash"));
        app.open_project(dir.path(), &ctx);
        (dir, app, ctx)
    }

    /// Wait for the background read of the project that a change started.
    fn settle(app: &mut App, ctx: &Context) {
        for _ in 0..200 {
            app.poll_indexing(ctx);
            if app.workspace.as_ref().is_some_and(|w| w.indexing.is_none()) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("the project was not read again");
    }

    /// Do what the menu asked and wait for the worker that does it, as frames would.
    fn act(app: &mut App, ctx: &Context, action: MenuAction) {
        app.tree_action(action, ctx);
        for _ in 0..500 {
            app.poll_tree_job(ctx);
            if !app.tree_busy() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the worker did not finish");
    }

    fn name_it(app: &mut App, ctx: &Context, kind: EditKind, text: &str) {
        app.tree_state.edit = Some(Edit::new(kind, text.to_owned()));
        act(app, ctx, MenuAction::Commit);
    }

    fn tab_paths(app: &App) -> Vec<PathBuf> {
        app.tabs.iter().map(|tab| tab.relative.clone()).collect()
    }

    #[test]
    fn a_new_file_is_created_empty_and_opened() {
        let (dir, mut app, ctx) = project();
        let kind = EditKind::New {
            parent: "src".into(),
            directory: false,
        };
        name_it(&mut app, &ctx, kind, "new.rs");
        assert_eq!(
            fs::read_to_string(dir.path().join("src/new.rs"))
                .ok()
                .as_deref(),
            Some("")
        );
        assert_eq!(tab_paths(&app), [PathBuf::from("src/new.rs")]);
        assert!(app.tree_state.edit.is_none());
    }

    #[test]
    fn a_new_directory_appears_in_the_tree_even_while_empty() {
        let (dir, mut app, ctx) = project();
        settle(&mut app, &ctx);
        let kind = EditKind::New {
            parent: PathBuf::new(),
            directory: true,
        };
        name_it(&mut app, &ctx, kind, "assets");
        assert!(dir.path().join("assets").is_dir());
        settle(&mut app, &ctx);
        let tree = &app.workspace.as_ref().expect("project").tree;
        assert!(tree.folders.contains_key(std::ffi::OsStr::new("assets")));
    }

    #[test]
    fn a_bad_or_taken_name_keeps_the_field_open_and_says_why() {
        let (dir, mut app, ctx) = project();
        for (text, expected) in [("a/b", "/"), ("", "name"), ("lib.rs", "exists")] {
            let kind = EditKind::New {
                parent: "src".into(),
                directory: false,
            };
            name_it(&mut app, &ctx, kind, text);
            let edit = app.tree_state.edit.as_ref().expect("the field stays open");
            let message = edit.error.as_deref().expect("a reason");
            assert!(message.contains(expected), "{text:?}: {message}");
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("src/lib.rs"))
                .ok()
                .as_deref(),
            Some("pub fn a() {}")
        );
        assert!(!dir.path().join("src/a").exists());
    }

    #[test]
    fn renaming_a_file_moves_its_open_tab_with_it() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("src/lib.rs"));
        app.open_tab(Path::new("README.md"));
        app.select(0);
        name_it(
            &mut app,
            &ctx,
            EditKind::Rename("src/lib.rs".into()),
            "core.rs",
        );
        assert!(!dir.path().join("src/lib.rs").exists());
        assert!(dir.path().join("src/core.rs").exists());
        let paths = tab_paths(&app);
        assert!(paths.contains(&PathBuf::from("src/core.rs")));
        assert!(paths.contains(&PathBuf::from("README.md")));
        let active = app.active.expect("a tab stays selected");
        assert_eq!(app.tabs[active].relative, Path::new("src/core.rs"));
    }

    #[test]
    fn renaming_a_directory_moves_the_tabs_inside_it() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("src/ui/mod.rs"));
        name_it(&mut app, &ctx, EditKind::Rename("src/ui".into()), "views");
        assert!(dir.path().join("src/views/mod.rs").exists());
        assert_eq!(tab_paths(&app), [PathBuf::from("src/views/mod.rs")]);
    }

    #[test]
    fn unsaved_work_blocks_a_rename_and_nothing_changes() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("src/lib.rs"));
        app.tabs[0].text.push_str("// typed");
        app.tree_state.edit = Some(Edit::new(EditKind::Rename("src".into()), "code".into()));
        act(&mut app, &ctx, MenuAction::Commit);
        assert!(dir.path().join("src/lib.rs").exists());
        assert!(!dir.path().join("code").exists());
        assert_eq!(app.status, t!("tree.status.unsaved"));
    }

    #[test]
    fn cut_and_paste_moves_a_directory_and_its_tabs() {
        let (dir, mut app, ctx) = project();
        fs::create_dir(dir.path().join("lib")).expect("target");
        app.open_tab(Path::new("src/ui/mod.rs"));
        act(&mut app, &ctx, MenuAction::Cut("src/ui".into()));
        act(&mut app, &ctx, MenuAction::Paste("lib".into()));
        assert!(!dir.path().join("src/ui").exists());
        assert!(dir.path().join("lib/ui/mod.rs").exists());
        assert_eq!(tab_paths(&app), [PathBuf::from("lib/ui/mod.rs")]);
        assert!(app.tree_state.clipboard.is_none(), "what was cut has moved");
    }

    #[test]
    fn a_directory_cannot_be_cut_into_itself() {
        let (dir, mut app, ctx) = project();
        act(&mut app, &ctx, MenuAction::Cut("src".into()));
        act(&mut app, &ctx, MenuAction::Paste("src/ui".into()));
        assert!(dir.path().join("src/ui/mod.rs").exists());
        assert!(app.status.contains("itself"), "{}", app.status);
    }

    #[test]
    fn a_copy_can_be_pasted_again_and_never_replaces_anything() {
        let (dir, mut app, ctx) = project();
        act(&mut app, &ctx, MenuAction::Copy("src/lib.rs".into()));
        act(&mut app, &ctx, MenuAction::Paste("src".into()));
        act(&mut app, &ctx, MenuAction::Paste("src".into()));
        for name in ["lib.rs", "lib copy.rs", "lib copy 2.rs"] {
            assert_eq!(
                fs::read_to_string(dir.path().join("src").join(name))
                    .ok()
                    .as_deref(),
                Some("pub fn a() {}"),
                "{name}"
            );
        }
        assert!(app.tree_state.clipboard.is_some());
    }

    #[test]
    fn pasting_beside_a_file_uses_the_directory_that_holds_it() {
        let (dir, mut app, ctx) = project();
        act(&mut app, &ctx, MenuAction::Copy("README.md".into()));
        let file_row = crate::ui::tree_menu::Target {
            path: Path::new("src/lib.rs"),
            directory: false,
            excluded: false,
            can_paste: true,
            shortcuts: &crate::shortcuts::Registry::default(),
        };
        act(&mut app, &ctx, MenuAction::Paste(file_row.container()));
        assert!(dir.path().join("src/README.md").exists());
    }

    #[test]
    fn excluding_a_directory_is_saved_with_the_project_and_can_be_undone() {
        let (dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), true),
        );
        settle(&mut app, &ctx);
        let config = fs::read_to_string(dir.path().join(".neruvik/config.json")).expect("saved");
        assert!(config.contains("src/ui"), "{config}");
        let workspace = app.workspace.as_ref().expect("project");
        assert!(!workspace.files.contains(&PathBuf::from("src/ui/mod.rs")));
        let ui = &workspace.tree.folders[std::ffi::OsStr::new("src")].folders
            [std::ffi::OsStr::new("ui")];
        assert!(ui.excluded);
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), false),
        );
        settle(&mut app, &ctx);
        let workspace = app.workspace.as_ref().expect("project");
        assert!(workspace.files.contains(&PathBuf::from("src/ui/mod.rs")));
        assert_eq!(workspace.settings.excluded_paths, Vec::<PathBuf>::new());
    }

    #[test]
    fn an_excluded_file_stays_in_the_tree_but_leaves_the_index() {
        let (_dir, mut app, ctx) = project();
        let file = PathBuf::from("src/lib.rs");
        act(&mut app, &ctx, MenuAction::SetExcluded(file.clone(), true));
        settle(&mut app, &ctx);
        let workspace = app.workspace.as_ref().expect("project");
        assert!(!workspace.files.contains(&file));
        assert_eq!(workspace.exclusions.paths[&file], Kind::File);
        assert!(node(&app, "src").files.contains_key("lib.rs"));
        assert!(node(&app, "src").excluded_files.contains("lib.rs"));
        act(&mut app, &ctx, MenuAction::SetExcluded(file.clone(), false));
        settle(&mut app, &ctx);
        assert!(
            app.workspace
                .as_ref()
                .expect("project")
                .files
                .contains(&file)
        );
    }

    #[test]
    fn patterns_exclude_until_they_are_removed_from_the_list() {
        let (dir, mut app, ctx) = project();
        settle_exclusions(&mut app, &ctx);
        app.exclusion_form.text = "**/u?".into();
        app.add_typed_exclusion(&ctx);
        // A second change waits for the first to be saved.
        app.exclusion_form.text = "gone".into();
        app.add_typed_exclusion(&ctx);
        settle_exclusions(&mut app, &ctx);
        let workspace = app.workspace.as_ref().expect("project");
        assert!(!workspace.files.contains(&PathBuf::from("src/ui/mod.rs")));
        assert_eq!(workspace.exclusions.patterns["**/u?"], 1);
        assert_eq!(workspace.exclusions.paths[Path::new("gone")], Kind::Missing);
        assert!(node(&app, "src/ui").excluded);
        // The menu cannot take back what a pattern excludes: it leads to the pattern.
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), false),
        );
        assert!(app.preferences_open);
        assert!(app.status.contains("**/u?"), "{}", app.status);
        app.change_exclusions(Change::Remove(Exclusion::Pattern("**/u?".into())), &ctx);
        settle_exclusions(&mut app, &ctx);
        assert!(!node(&app, "src/ui").excluded);
        let config = fs::read_to_string(dir.path().join(".neruvik/config.json")).expect("saved");
        assert!(!config.contains("u?"), "{config}");
    }

    #[test]
    fn reload_from_disk_shows_what_changed_outside_the_editor() {
        let (dir, mut app, ctx) = project();
        settle(&mut app, &ctx);
        fs::write(dir.path().join("added.txt"), "x").expect("file");
        act(&mut app, &ctx, MenuAction::Reload(PathBuf::new()));
        settle(&mut app, &ctx);
        let files = &app.workspace.as_ref().expect("project").files;
        assert!(files.contains(&PathBuf::from("added.txt")));
    }

    #[test]
    fn copied_paths_reach_the_clipboard_in_both_forms() {
        let (dir, mut app, ctx) = project();
        // Built from its parts, as the tree holds paths: Windows joins them with `\`.
        let lib = Path::new("src").join("lib.rs");
        for (style, expected) in [
            (PathStyle::Relative, "src/lib.rs".to_owned()),
            (
                PathStyle::Absolute,
                dunce::canonicalize(dir.path().join("src/lib.rs"))
                    .expect("path")
                    .display()
                    .to_string(),
            ),
        ] {
            act(&mut app, &ctx, MenuAction::CopyPath(lib.clone(), style));
            let copied = ctx.output(|output| {
                output
                    .commands
                    .iter()
                    .rev()
                    .find_map(|command| match command {
                        egui::OutputCommand::CopyText(text) => Some(text.clone()),
                        _ => None,
                    })
            });
            assert_eq!(copied.as_deref(), Some(expected.as_str()));
        }
    }

    #[test]
    fn the_interface_does_not_wait_for_the_disk() {
        let (dir, mut app, ctx) = project();
        app.tree_state.edit = Some(Edit::new(
            EditKind::New {
                parent: "src".into(),
                directory: false,
            },
            "later.rs".into(),
        ));
        app.tree_action(MenuAction::Commit, &ctx);
        // The call returned with the work started, not applied: nothing opened yet.
        assert!(app.tree_busy());
        assert!(app.tabs.is_empty());
        assert!(app.tree_state.edit.is_none());
        for _ in 0..500 {
            app.poll_tree_job(&ctx);
            if !app.tree_busy() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(dir.path().join("src/later.rs").exists());
        assert_eq!(tab_paths(&app), [PathBuf::from("src/later.rs")]);
    }

    #[test]
    fn a_second_change_waits_until_the_first_is_taken() {
        let (dir, mut app, ctx) = project();
        app.tree_action(MenuAction::Copy("README.md".into()), &ctx);
        app.tree_action(MenuAction::Paste(PathBuf::new()), &ctx);
        assert!(app.tree_busy());
        // Ignored while the first change is still to be taken.
        app.tree_action(MenuAction::Paste(PathBuf::new()), &ctx);
        for _ in 0..500 {
            app.poll_tree_job(&ctx);
            if !app.tree_busy() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(dir.path().join("README copy.md").exists());
        assert!(!dir.path().join("README copy 2.md").exists());
    }

    #[test]
    fn a_failed_paste_is_reported_in_the_status_bar() {
        let (_dir, mut app, ctx) = project();
        act(&mut app, &ctx, MenuAction::Copy("gone.txt".into()));
        act(&mut app, &ctx, MenuAction::Paste(PathBuf::new()));
        assert!(app.status.starts_with("Paste failed"), "{}", app.status);
    }

    #[test]
    fn dropping_an_entry_on_a_directory_moves_it_and_its_open_tab() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("README.md"));
        act(
            &mut app,
            &ctx,
            MenuAction::Move {
                path: "README.md".into(),
                into: "src/ui".into(),
            },
        );
        assert!(!dir.path().join("README.md").exists());
        assert!(dir.path().join("src/ui/README.md").exists());
        assert_eq!(tab_paths(&app), [PathBuf::from("src/ui/README.md")]);
    }

    #[test]
    fn a_directory_dropped_into_itself_stays_and_says_why() {
        let (dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::Move {
                path: "src".into(),
                into: "src/ui".into(),
            },
        );
        assert!(dir.path().join("src/ui/mod.rs").exists());
        assert!(app.status.starts_with("Paste failed"), "{}", app.status);
    }

    #[test]
    fn unsaved_work_blocks_a_move() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("src/lib.rs"));
        app.tabs[0].text.push_str("// typed");
        act(
            &mut app,
            &ctx,
            MenuAction::Move {
                path: "src/lib.rs".into(),
                into: "src/ui".into(),
            },
        );
        assert!(dir.path().join("src/lib.rs").exists());
    }

    #[test]
    fn deleting_asks_first_and_changes_nothing_until_confirmed() {
        let (dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::Delete {
                path: "src/lib.rs".into(),
                directory: false,
            },
        );
        assert_eq!(
            app.tree_state.confirm_delete,
            Some((PathBuf::from("src/lib.rs"), false))
        );
        assert!(dir.path().join("src/lib.rs").exists());
        act(&mut app, &ctx, MenuAction::Cancel);
        assert!(app.tree_state.confirm_delete.is_none());
        assert!(dir.path().join("src/lib.rs").exists());
        act(
            &mut app,
            &ctx,
            MenuAction::ConfirmDelete("src/lib.rs".into()),
        );
        assert!(!dir.path().join("src/lib.rs").exists());
        assert!(dir.path().join(".neruvik/trash/lib.rs").exists());
    }

    #[test]
    fn deleting_a_directory_removes_it_closes_its_tabs_and_forgets_its_clipboard() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("src/ui/mod.rs"));
        app.open_tab(Path::new("README.md"));
        act(&mut app, &ctx, MenuAction::Copy("src/ui".into()));
        act(&mut app, &ctx, MenuAction::ConfirmDelete("src".into()));
        assert!(!dir.path().join("src").exists());
        assert_eq!(tab_paths(&app), [PathBuf::from("README.md")]);
        assert!(app.tree_state.clipboard.is_none());
        assert!(dir.path().join("README.md").exists());
    }

    #[test]
    fn unsaved_work_blocks_a_delete() {
        let (dir, mut app, ctx) = project();
        app.open_tab(Path::new("src/lib.rs"));
        app.tabs[0].text.push_str("// typed");
        act(&mut app, &ctx, MenuAction::ConfirmDelete("src".into()));
        assert!(dir.path().join("src/lib.rs").exists());
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.status, t!("tree.status.unsaved_delete"));
    }

    #[test]
    fn a_delete_that_fails_is_reported() {
        let (_dir, mut app, ctx) = project();
        act(&mut app, &ctx, MenuAction::ConfirmDelete("gone.txt".into()));
        assert!(
            app.status.starts_with("Could not move it to the trash"),
            "{}",
            app.status
        );
    }

    fn node<'a>(app: &'a App, path: &str) -> &'a crate::Tree {
        let mut tree = &app.workspace.as_ref().expect("project").tree;
        for part in path.split('/') {
            tree = &tree.folders[std::ffi::OsStr::new(part)];
        }
        tree
    }

    fn settle_all(app: &mut App, ctx: &Context) {
        settle(app, ctx);
        for _ in 0..200 {
            app.poll_tree_job(ctx);
            if !app.tree_busy() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until every change to the exclusions is saved and the project is read with them.
    fn settle_exclusions(app: &mut App, ctx: &Context) {
        for _ in 0..3 {
            settle_all(app, ctx);
            app.poll_exclusions(ctx);
        }
    }

    #[test]
    fn an_excluded_directory_is_read_when_opened_but_stays_out_of_the_index() {
        let (_dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), true),
        );
        settle(&mut app, &ctx);
        let ui = node(&app, "src/ui");
        assert!(
            ui.excluded && !ui.loaded && ui.files.is_empty(),
            "nothing is read yet"
        );
        act(&mut app, &ctx, MenuAction::LoadExcluded("src/ui".into()));
        let ui = node(&app, "src/ui");
        assert!(ui.loaded);
        assert!(
            ui.files.contains_key("mod.rs"),
            "the contents can be browsed"
        );
        let workspace = app.workspace.as_ref().expect("project");
        assert!(
            !workspace.files.contains(&PathBuf::from("src/ui/mod.rs")),
            "but not searched"
        );
        assert!(app.tree_state.loading.is_empty());
    }

    #[test]
    fn an_excluded_directory_is_not_watched_but_a_reload_reads_it_again() {
        let (dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), true),
        );
        settle(&mut app, &ctx);
        act(&mut app, &ctx, MenuAction::LoadExcluded("src/ui".into()));
        fs::write(dir.path().join("src/ui/added.rs"), "x").expect("file");
        // A reading nobody asked for leaves what was read from the excluded directory alone.
        app.workspace.as_mut().expect("project").refresh(&ctx);
        settle_all(&mut app, &ctx);
        assert!(!node(&app, "src/ui").files.contains_key("added.rs"));
        assert!(node(&app, "src/ui").files.contains_key("mod.rs"));
        // The person's reload does.
        act(&mut app, &ctx, MenuAction::Reload("src/ui".into()));
        settle_all(&mut app, &ctx);
        assert!(node(&app, "src/ui").files.contains_key("added.rs"));
        let workspace = app.workspace.as_ref().expect("project");
        assert!(!workspace.files.contains(&PathBuf::from("src/ui/added.rs")));
    }

    #[test]
    fn reloading_an_excluded_directory_that_was_never_opened_reads_it() {
        let (_dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), true),
        );
        settle(&mut app, &ctx);
        act(&mut app, &ctx, MenuAction::Reload("src/ui".into()));
        settle_all(&mut app, &ctx);
        assert!(node(&app, "src/ui").files.contains_key("mod.rs"));
    }

    #[test]
    fn what_was_read_from_a_directory_is_dropped_when_it_is_no_longer_excluded() {
        let (_dir, mut app, ctx) = project();
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), true),
        );
        settle(&mut app, &ctx);
        act(&mut app, &ctx, MenuAction::LoadExcluded("src/ui".into()));
        act(
            &mut app,
            &ctx,
            MenuAction::SetExcluded("src/ui".into(), false),
        );
        settle(&mut app, &ctx);
        let workspace = app.workspace.as_ref().expect("project");
        assert!(
            workspace.excluded_contents.is_empty()
                || !workspace
                    .excluded_contents
                    .contains_key(Path::new("src/ui"))
        );
        assert!(workspace.files.contains(&PathBuf::from("src/ui/mod.rs")));
        assert!(!node(&app, "src/ui").excluded);
    }
}
