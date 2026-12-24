use super::{Changes, Entry, Error, Outside, RESTARTS, Refresh, State};
use crate::RunUiQuiet as _;
use crate::autosave;
use crate::preferences::AutoSave;
use crate::ui::editor::{editor_selection, view_id};
use crate::{App, Context, Workspace};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct Project {
    app: App,
    ctx: Context,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

impl Project {
    /// A project with `a.txt` open.
    fn new(text: &str) -> Self {
        let dir = tempfile::tempdir().expect("project");
        let root = dunce::canonicalize(dir.path()).expect("root");
        fs::create_dir(root.join("src")).expect("directory");
        fs::write(root.join("a.txt"), text).expect("file");
        fs::write(root.join("src/b.txt"), "b\n").expect("file");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.language_servers = false;
        app.open_project(&root, &ctx);
        app.open_tab(Path::new("a.txt"));
        let mut project = Self {
            app,
            ctx,
            root,
            _dir: dir,
        };
        project.settle();
        project
    }

    /// Waits until the project was read.
    fn settle(&mut self) {
        for _ in 0..500 {
            self.app.poll_indexing(&self.ctx);
            if self.workspace().indexing.is_none() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the project was not read");
    }

    fn workspace(&self) -> &Workspace {
        self.app.workspace.as_ref().expect("project")
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.root.join(path), text).expect("write");
    }

    fn disk(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).expect("read")
    }

    fn told(&mut self, entries: &[(&str, Entry)]) {
        let entries = entries.iter().map(|(path, entry)| (path.into(), *entry));
        let changes = Changes {
            entries: entries.collect(),
            ..Changes::default()
        };
        self.app.take_changes(changes, &self.ctx);
    }

    fn outside(&self) -> Option<&Outside> {
        self.app.tabs[0].outside.as_ref()
    }

    fn edit(&mut self, text: &str) {
        let tab = &mut self.app.tabs[0];
        tab.text = text.into();
        tab.changes += 1;
    }
}

#[test]
fn an_unchanged_tab_follows_the_disk_and_the_caret_stays_with_its_line() {
    let mut project = Project::new("one\ntwo\nthree\n");
    project.app.tabs[0].view.cursor = 5;
    project.write("a.txt", "zero\none\ntwo\nthree, changed\n");
    project.told(&[("a.txt", Entry::File)]);
    let tab = &project.app.tabs[0];
    assert_eq!(tab.text, "zero\none\ntwo\nthree, changed\n");
    assert!(!tab.dirty());
    assert_eq!(tab.view.cursor, 10, "after the t of two");
    let id = view_id(Some(&project.root), tab);
    assert_eq!(
        editor_selection(&project.ctx, id, &tab.view.folds),
        Some((10, 10))
    );
    assert_eq!(project.outside(), None);
}

#[test]
fn line_endings_follow_the_disk_too() {
    let mut project = Project::new("one\ntwo\n");
    project.write("a.txt", "one\r\ntwo\r\n");
    project.told(&[("a.txt", Entry::File)]);
    assert!(project.app.tabs[0].format.crlf && !project.app.tabs[0].dirty());
}

#[test]
fn unsaved_changes_stay_until_the_person_decides() {
    let mut project = Project::new("one\n");
    project.edit("mine\n");
    project.write("a.txt", "theirs\n");
    project.told(&[("a.txt", Entry::File)]);
    assert_eq!(
        project.outside(),
        Some(&Outside::Changed("theirs\n".into()))
    );
    assert_eq!(project.app.tabs[0].text, "mine\n");

    project.app.keep_mine(0);
    assert_eq!(project.outside(), None);
    assert!(project.app.tabs[0].dirty());
    assert_eq!(project.disk("a.txt"), "theirs\n", "keeping is not saving");
    let ctx = project.ctx.clone();
    project.app.save(&ctx);
    assert_eq!(project.disk("a.txt"), "mine\n");
}

#[test]
fn a_change_after_keeping_mine_asks_again() {
    let mut project = Project::new("one\n");
    project.edit("mine\n");
    project.write("a.txt", "theirs\n");
    project.told(&[("a.txt", Entry::File)]);
    project.write("a.txt", "theirs again\n");
    project.app.keep_mine(0);
    let ctx = project.ctx.clone();
    project.app.save(&ctx);
    assert_eq!(project.disk("a.txt"), "theirs again\n");
    assert_eq!(
        project.outside(),
        Some(&Outside::Changed("theirs again\n".into())),
        "the refused save finds it without the plugin"
    );
}

#[test]
fn loading_from_disk_can_be_undone() {
    let mut project = Project::new("one\n");
    project.edit("mine\n");
    project.write("a.txt", "theirs\n");
    project.told(&[("a.txt", Entry::File)]);
    let ctx = project.ctx.clone();
    project.app.reload_outside(0, &ctx);
    let tab = &mut project.app.tabs[0];
    assert_eq!((tab.text.as_str(), tab.dirty()), ("theirs\n", false));
    assert_eq!(tab.outside, None);
    let now = crate::undo::Snapshot::new(&tab.text, &[]);
    let (_, before) = tab.undo.undo(&now).expect("a step").into_parts();
    assert_eq!(before, "mine\n");
}

#[test]
fn the_same_text_on_both_sides_is_no_conflict() {
    let mut project = Project::new("one\n");
    project.edit("two\n");
    project.write("a.txt", "two\n");
    project.told(&[("a.txt", Entry::File)]);
    assert_eq!(project.outside(), None);
    assert!(!project.app.tabs[0].dirty());
}

#[test]
fn what_the_editor_saved_is_not_a_change_from_outside() {
    let mut project = Project::new("one\n");
    project.edit("two\n");
    let ctx = project.ctx.clone();
    project.app.save(&ctx);
    project.edit("two and more\n");
    project.told(&[("a.txt", Entry::File)]);
    assert_eq!(project.outside(), None);
    assert_eq!(project.app.tabs[0].text, "two and more\n");
}

#[test]
fn a_deleted_file_keeps_its_tab_and_can_be_saved_again() {
    let mut project = Project::new("one\n");
    fs::remove_file(project.root.join("a.txt")).expect("remove");
    project.told(&[("a.txt", Entry::Gone)]);
    assert_eq!(project.outside(), Some(&Outside::Deleted));
    assert_eq!(project.app.tabs[0].text, "one\n");
    let ctx = project.ctx.clone();
    project.app.save(&ctx);
    assert_eq!(project.disk("a.txt"), "one\n");
    assert_eq!(project.outside(), None);
}

#[test]
fn a_file_of_a_deleted_directory_is_saved_again_with_the_directory() {
    let mut project = Project::new("one\n");
    project.app.close_tab(0);
    project.app.open_tab(Path::new("src/b.txt"));
    fs::remove_dir_all(project.root.join("src")).expect("remove");
    project.told(&[("src", Entry::Gone)]);
    assert_eq!(project.outside(), Some(&Outside::Deleted));
    let ctx = project.ctx.clone();
    project.app.save_deleted(0, &ctx);
    assert_eq!(project.disk("src/b.txt"), "b\n");
}

#[test]
fn saving_a_deleted_file_again_never_replaces_one_that_came_back() {
    let mut project = Project::new("one\n");
    project.edit("mine\n");
    fs::remove_file(project.root.join("a.txt")).expect("remove");
    project.told(&[("a.txt", Entry::Gone)]);
    project.write("a.txt", "new\n");
    let ctx = project.ctx.clone();
    project.app.save_deleted(0, &ctx);
    assert_eq!(project.disk("a.txt"), "new\n");
    assert_eq!(project.outside(), Some(&Outside::Changed("new\n".into())));
}

#[test]
fn a_deleted_file_that_comes_back_needs_no_decision() {
    let mut project = Project::new("one\n");
    fs::remove_file(project.root.join("a.txt")).expect("remove");
    project.told(&[("a.txt", Entry::Gone)]);
    project.write("a.txt", "two\n");
    project.told(&[("a.txt", Entry::File)]);
    assert_eq!(project.outside(), None);
    assert_eq!(project.app.tabs[0].text, "two\n");
}

#[test]
fn a_file_that_cannot_be_shown_anymore_keeps_the_text_of_its_tab() {
    let mut project = Project::new("one\n");
    fs::write(project.root.join("a.txt"), b"\0\xff\xfe").expect("write");
    project.told(&[("a.txt", Entry::File)]);
    assert!(matches!(project.outside(), Some(Outside::Unreadable(_))));
    assert_eq!(project.app.tabs[0].text, "one\n");
}

#[test]
fn autosave_waits_for_the_decision() {
    let mut project = Project::new("one\n");
    project.app.preferences.auto_save = AutoSave::AfterDelay;
    project.edit("mine\n");
    fs::remove_file(project.root.join("a.txt")).expect("remove");
    project.told(&[("a.txt", Entry::Gone)]);
    let ctx = project.ctx.clone();
    project.app.tabs[0].auto_save = autosave::State::default();
    project.app.save_automatically(0, &ctx);
    assert!(!project.app.tabs[0].saving());
    assert!(!project.root.join("a.txt").exists());
}

#[test]
fn neruviks_own_and_excluded_files_are_left_alone() {
    let mut project = Project::new("one\n");
    project.app.close_tab(0);
    project.write(".neruvik/scratches/note.txt", "note\n");
    project
        .app
        .open_tab(Path::new(".neruvik/scratches/note.txt"));
    project.app.open_tab(Path::new("src/b.txt"));
    let workspace = project.app.workspace.as_mut().expect("project");
    workspace.settings.excluded_paths.push("src".into());
    project.write(".neruvik/scratches/note.txt", "changed\n");
    project.write("src/b.txt", "changed\n");
    let ctx = project.ctx.clone();
    project.app.check_all_tabs(&ctx);
    let texts: Vec<_> = project
        .app
        .tabs
        .iter()
        .map(|tab| tab.text.as_str())
        .collect();
    assert_eq!(texts, ["note\n", "b\n"]);
}

#[test]
fn a_tab_follows_its_file_to_a_new_name() {
    let mut project = Project::new("one\n");
    let moved = [("a.txt".into(), "c.txt".into())];
    fs::rename(project.root.join("a.txt"), project.root.join("c.txt")).expect("rename");
    project.app.follow_moves(&moved);
    assert_eq!(project.app.tabs[0].relative, Path::new("c.txt"));
    assert_eq!(project.outside(), None);
}

#[test]
fn a_tab_stays_when_its_file_was_only_moved_aside() {
    let mut project = Project::new("one\n");
    let moved = [("a.txt".into(), "a.txt~".into())];
    fs::rename(project.root.join("a.txt"), project.root.join("a.txt~")).expect("rename");
    project.write("a.txt", "two\n");
    project.app.follow_moves(&moved);
    project.told(&[("a.txt", Entry::File), ("a.txt~", Entry::File)]);
    assert_eq!(project.app.tabs[0].relative, Path::new("a.txt"));
    assert_eq!(project.app.tabs[0].text, "two\n");
}

#[test]
fn unsaved_changes_do_not_move_with_the_file() {
    let mut project = Project::new("one\n");
    project.edit("mine\n");
    let moved = [("a.txt".into(), "c.txt".into())];
    fs::rename(project.root.join("a.txt"), project.root.join("c.txt")).expect("rename");
    project.app.follow_moves(&moved);
    project.told(&[("a.txt", Entry::Gone), ("c.txt", Entry::File)]);
    assert_eq!(project.outside(), Some(&Outside::Deleted));
    assert_eq!(project.app.tabs[0].text, "mine\n");
}

#[test]
fn only_what_the_tree_does_not_show_makes_it_outdated() {
    let project = Project::new("one\n");
    let outdated = |path: &str, entry| project.workspace().outdated(Path::new(path), entry);
    assert!(!outdated("a.txt", Entry::File), "changed in place");
    assert!(!outdated("src", Entry::Directory));
    assert!(!outdated("a.tmp", Entry::Gone), "came and went");
    assert!(outdated("new.txt", Entry::File));
    assert!(outdated("empty", Entry::Directory));
    assert!(outdated("src", Entry::Gone));
    assert!(outdated("src/b.txt", Entry::Gone));
}

#[test]
fn a_new_file_appears_in_the_tree_and_a_burst_waits_for_its_turn() {
    let mut project = Project::new("one\n");
    let ctx = project.ctx.clone();
    project.write("new.txt", "");
    project.told(&[("new.txt", Entry::File)]);
    project.app.refresh_changed(&ctx);
    project.settle();
    assert!(project.workspace().files.contains(&"new.txt".into()));

    project.write("later.txt", "");
    project.told(&[("later.txt", Entry::File)]);
    project.app.refresh_changed(&ctx);
    assert!(
        project.workspace().indexing.is_none(),
        "too soon after the last"
    );
    project.app.watch.refreshed = None;
    project.app.refresh_changed(&ctx);
    project.settle();
    assert!(project.workspace().files.contains(&"later.txt".into()));
}

#[test]
fn the_rows_of_the_tree_stay_put_while_it_is_read_again() {
    let mut project = Project::new("one\n");
    let rows = |project: &mut Project| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..egui::RawInput::default()
        };
        let app = &mut project.app;
        let ctx = project.ctx.clone();
        for _ in 0..3 {
            let _ = ctx.run_ui_quiet(input.clone(), |ui| app.draw(ui));
        }
        let (_, rows) = app.drops.tree.as_ref().expect("the tree on screen");
        assert_ne!(rows.as_slice(), []);
        rows.iter().map(|(rect, _)| rect.top()).collect::<Vec<_>>()
    };
    let before = rows(&mut project);
    let (_reading, indexing) = mpsc::channel();
    project.app.workspace.as_mut().expect("project").indexing = Some(indexing);
    assert_eq!(
        rows(&mut project),
        before,
        "a click lands where it was aimed"
    );
}

#[test]
fn a_crash_starts_the_worker_again_a_few_times() {
    let mut project = Project::new("one\n");
    let ctx = project.ctx.clone();
    for _ in 0..RESTARTS {
        project.app.watch_failed(Error::Failed, &ctx);
        assert_eq!(project.app.watch.state, State::Starting);
    }
    project.app.watch_failed(Error::Failed, &ctx);
    assert_eq!(project.app.watch.state, State::Failed(Error::Failed));

    // What changed while nobody watched is found when it runs again.
    project.write("a.txt", "two\n");
    project.app.restart_watch(&ctx);
    let started = super::Started { limited: false };
    project.app.watch_started(started, &ctx);
    assert_eq!(project.app.tabs[0].text, "two\n");
    assert_eq!(project.app.watch.refresh, Some(Refresh::Tree));
}

#[test]
fn a_missing_plugin_is_not_started_over_and_over() {
    let mut project = Project::new("one\n");
    let ctx = project.ctx.clone();
    project.app.watch_failed(Error::Missing, &ctx);
    assert_eq!(project.app.watch.state, State::Failed(Error::Missing));
    assert_eq!(project.app.watch.restarts, 0);
}
