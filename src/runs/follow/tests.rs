use crate::runs::editor::{Action, Page};
use crate::testing::Runner;
use crate::{App, Context};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, io};

const CONFIG: &str = ".neruvik/config.json";

/// Files that Neruvik wrote before detected configurations stayed in the list (commit 7162672).
const OLD_CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/qa/fixtures/old-run-files/config.json"
));
const OLD_SESSION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/qa/fixtures/old-run-files/session.json"
));

struct Project {
    directory: tempfile::TempDir,
    ctx: Context,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> io::Result<Self> {
        let project = Self {
            directory: tempfile::tempdir()?,
            ctx: Context::default(),
        };
        for (path, text) in files {
            project.write(path, text)?;
        }
        Ok(project)
    }

    fn write(&self, path: &str, text: &str) -> io::Result<()> {
        let path = self.directory.path().join(path);
        fs::create_dir_all(path.parent().unwrap_or(self.directory.path()))?;
        fs::write(path, text)
    }

    fn read(&self, path: &str) -> io::Result<String> {
        fs::read_to_string(self.directory.path().join(path))
    }

    fn config(&self) -> serde_json::Value {
        serde_json::from_str(&self.read(CONFIG).unwrap()).unwrap()
    }

    fn open(&self) -> App {
        let mut app = App::new(&self.ctx, None);
        app.recent_path = None;
        app.open_project(self.directory.path(), &self.ctx);
        app
    }

    /// Reads the project again, as a change that the watcher tells about does.
    fn follow(&self, app: &mut App) {
        app.request_detection(&self.ctx);
        let limit = Instant::now() + Duration::from_secs(8);
        while app.detection.running.is_some() {
            assert!(Instant::now() < limit, "the project is not read");
            app.poll_detection(&self.ctx);
            std::thread::yield_now();
        }
    }

    fn save(&self, app: &mut App) {
        app.save_run_configurations(crate::runs::editor::Then::Stay, &self.ctx)
            .unwrap();
    }
}

fn names(app: &App) -> Vec<String> {
    let runs = &app.workspace.as_ref().unwrap().runs;
    runs.iter().map(|run| run.name.clone()).collect()
}

fn chosen(app: &App) -> String {
    names(app)[app.task].clone()
}

fn drafts(app: &App) -> Vec<String> {
    let editor = app.run_editor.as_ref().unwrap();
    let drafts = editor.drafts.iter();
    drafts.map(|draft| draft.name.clone()).collect()
}

fn index(app: &App, name: &str) -> usize {
    drafts(app)
        .iter()
        .position(|draft| draft == name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", drafts(app)))
}

fn act(app: &mut App, action: Action) {
    app.run_editor.as_mut().unwrap().act(action);
}

const CARGO: (&str, &str) = ("Cargo.toml", "[package]\n");
const PACKAGE: (&str, &str) = ("package.json", r#"{"scripts":{"dev":"x","lint":"x"}}"#);

#[test]
fn files_of_an_older_version_stay_as_they_are_and_gain_what_is_detected() -> io::Result<()> {
    let project = Project::new(&[
        CARGO,
        PACKAGE,
        ("Makefile", "test:\n"),
        (CONFIG, OLD_CONFIG),
        (".neruvik/session.json", OLD_SESSION),
    ])?;
    let mut app = project.open();
    assert_eq!(project.read(CONFIG)?, OLD_CONFIG);
    assert_eq!(
        names(&app),
        [
            "Cargo · Testy",
            "Make · Domy\u{15b}lny cel",
            "Make",
            "npm run dev",
            "npm run lint"
        ]
    );
    assert_eq!(chosen(&app), "Make");
    let runs = &app.workspace.as_ref().unwrap().runs;
    assert_eq!(runs[2].target.as_deref(), Some("b14d6c76000c"));
    assert_eq!(runs[2].variables, "STAGE=old");
    // Saving a change keeps the person's configurations and adds no detected one to them.
    app.open_run_editor();
    let editor = app.run_editor.as_mut().unwrap();
    assert!(!editor.dirty());
    editor.drafts[0].variables = "A=1".into();
    project.save(&mut app);
    let saved = project.config();
    let mut expected: serde_json::Value = serde_json::from_str(OLD_CONFIG)?;
    expected["run_configurations"][0]["variables"] = "A=1".into();
    // The switches of plugins hold for all projects now, so the project does not keep them.
    expected.as_object_mut().unwrap().remove("disabled_plugins");
    assert_eq!(saved, expected);
    Ok(())
}

#[test]
fn detected_configurations_come_and_go_with_the_project() -> io::Result<()> {
    let project = Project::new(&[CARGO])?;
    let mut app = project.open();
    assert_eq!(names(&app).len(), 1);
    project.write("Makefile", "all:\n")?;
    project.write("vendor/bin/phpunit", "")?;
    project.write("go.mod", "module x\n")?;
    project.write("composer.json", r#"{"scripts":{"cs":"phpcs"}}"#)?;
    project.follow(&mut app);
    assert_eq!(names(&app).len(), 5, "{:?}", names(&app));
    assert_eq!(
        project.config()["run_configurations"],
        serde_json::json!([])
    );
    fs::remove_file(project.directory.path().join("Makefile"))?;
    project.follow(&mut app);
    assert_eq!(names(&app).len(), 4);
    Ok(())
}

#[test]
fn the_chosen_one_stays_chosen_while_it_is_away_and_after_a_restart() -> io::Result<()> {
    let project = Project::new(&[CARGO, PACKAGE])?;
    let mut app = project.open();
    let lint = names(&app)
        .iter()
        .position(|n| n == "npm run lint")
        .unwrap();
    app.choose_run(lint);
    // Another package manager is the same script.
    project.write("pnpm-lock.yaml", "")?;
    project.follow(&mut app);
    assert_eq!(chosen(&app), "pnpm run lint");
    fs::remove_file(project.directory.path().join("package.json"))?;
    project.follow(&mut app);
    assert_eq!(names(&app).len(), 1);
    assert_eq!(app.task, 0);
    app.persist_session();
    let mut again = project.open();
    project.write(PACKAGE.0, PACKAGE.1)?;
    project.follow(&mut again);
    assert_eq!(chosen(&again), "pnpm run lint");
    // A choice of the person ends the wait.
    fs::remove_file(project.directory.path().join("package.json"))?;
    project.follow(&mut again);
    again.choose_run(0);
    project.write(PACKAGE.0, PACKAGE.1)?;
    project.follow(&mut again);
    assert_eq!(again.task, 0);
    Ok(())
}

#[test]
fn a_changed_detected_one_is_the_persons_and_stays_when_its_script_goes() -> io::Result<()> {
    let project = Project::new(&[CARGO, PACKAGE])?;
    let mut app = project.open();
    app.open_run_editor();
    let at = index(&app, "npm run lint");
    app.run_editor.as_mut().unwrap().drafts[at].variables = "CI=1".into();
    app.run_editor.as_mut().unwrap().page = Page::Config(at);
    project.save(&mut app);
    let saved = project.config();
    let saved = saved["run_configurations"].as_array().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["detected"], "package.json:.:lint");
    assert_eq!(saved[0]["variables"], "CI=1");
    // It is the first one now, shown once, and its page stays open.
    assert_eq!(
        names(&app),
        ["npm run lint", "Cargo · Tests", "npm run dev"]
    );
    assert_eq!(drafts(&app), names(&app));
    let editor = app.run_editor.as_ref().unwrap();
    assert_eq!(editor.page, Page::Config(0));
    assert!(!editor.dirty());
    project.write("package.json", r#"{"scripts":{}}"#)?;
    project.follow(&mut app);
    assert_eq!(names(&app), ["npm run lint", "Cargo · Tests"]);
    project.write(PACKAGE.0, PACKAGE.1)?;
    project.follow(&mut app);
    assert_eq!(names(&app).len(), 3);
    // Without it the detected one is back.
    act(&mut app, Action::DeleteConfig(0));
    project.save(&mut app);
    assert_eq!(
        project.config()["run_configurations"],
        serde_json::json!([])
    );
    assert_eq!(names(&app).len(), 3);
    Ok(())
}

#[test]
fn what_is_not_saved_stays_while_the_project_changes() -> io::Result<()> {
    let project = Project::new(&[CARGO, PACKAGE])?;
    let mut app = project.open();
    app.open_run_editor();
    let lint = index(&app, "npm run lint");
    let editor = app.run_editor.as_mut().unwrap();
    editor.drafts[lint].args = "run lint --fix".into();
    editor.page = Page::Config(lint);
    act(&mut app, Action::Template(0));
    let editor = app.run_editor.as_mut().unwrap();
    editor.drafts[0].name = "Own".into();
    let at = index(&app, "npm run lint");
    app.run_editor.as_mut().unwrap().page = Page::Config(at);
    // Its script goes, and others come.
    project.write("package.json", r#"{"scripts":{"a":"x","dev":"x"}}"#)?;
    project.follow(&mut app);
    assert_eq!(
        drafts(&app),
        [
            "Own",
            "Cargo · Tests",
            "npm run a",
            "npm run dev",
            "npm run lint"
        ]
    );
    let editor = app.run_editor.as_ref().unwrap();
    assert_eq!(editor.page, Page::Config(4));
    assert_eq!(editor.drafts[4].args, "run lint --fix");
    project.save(&mut app);
    assert_eq!(
        names(&app),
        [
            "Own",
            "npm run lint",
            "Cargo · Tests",
            "npm run a",
            "npm run dev"
        ]
    );
    // A change of the project alone is nothing to save.
    project.write("Makefile", "all:\n")?;
    project.follow(&mut app);
    assert!(!app.run_editor.as_ref().unwrap().dirty());
    assert_eq!(names(&app).len(), 6);
    Ok(())
}

#[test]
fn a_hidden_one_stays_hidden_until_it_is_brought_back() -> io::Result<()> {
    let project = Project::new(&[CARGO, PACKAGE])?;
    let mut app = project.open();
    app.open_run_editor();
    let dev = index(&app, "npm run dev");
    act(&mut app, Action::Hide(dev));
    assert!(app.run_editor.as_ref().unwrap().dirty());
    act(&mut app, Action::Discard);
    assert_eq!(drafts(&app).len(), 3);
    act(&mut app, Action::Hide(dev));
    project.save(&mut app);
    assert_eq!(names(&app), ["Cargo · Tests", "npm run lint"]);
    assert_eq!(
        project.config()["hidden_runs"],
        serde_json::json!(["package.json:.:dev"])
    );
    // Also after the script was away, and after a restart.
    project.write("package.json", "{")?;
    project.follow(&mut app);
    project.write(PACKAGE.0, PACKAGE.1)?;
    let mut again = project.open();
    assert_eq!(names(&again), ["Cargo · Tests", "npm run lint"]);
    again.open_run_editor();
    act(&mut again, Action::Restore("package.json:.:dev".into()));
    project.save(&mut again);
    assert_eq!(names(&again).len(), 3);
    assert!(project.config().get("hidden_runs").is_none());
    Ok(())
}

#[test]
fn a_saved_configuration_in_a_target_decides_where_tests_run() -> io::Result<()> {
    const SAVED: &str = r#"{"run_configurations":[{"name":"In a container","program":"php",
        "args":"vendor/bin/phpunit -v","directory":".","target":"t1"}]}"#;
    let project = Project::new(&[("vendor/bin/phpunit", ""), (CONFIG, SAVED)])?;
    let app = project.open();
    // The detected one, without a target, is there too.
    assert_eq!(names(&app), ["In a container", "PHPUnit"]);
    let runner = Runner::detect(Path::new(project.directory.path()));
    let runner = *runner.first().unwrap();
    assert_eq!(
        app.test_place(runner),
        crate::testing::Place::Target("t1".into())
    );
    Ok(())
}

#[test]
fn lock_files_and_directories_of_frameworks_look_for_them_again() -> io::Result<()> {
    let project = Project::new(&[CARGO])?;
    let mut app = project.open();
    let changed = |path: &str, entry| neruvik_watch::Changes {
        entries: [(path.into(), entry)].into(),
        ..neruvik_watch::Changes::default()
    };
    for (path, expected) in [
        ("pnpm-lock.yaml", true),
        ("apps/api/yarn.lock", true),
        ("package.json", true),
        ("bin/console", true),
        ("apps", true),
        ("apps/api", true),
        ("bin", true),
        ("Makefile", false),
        ("src/package.json", false),
        ("src/main.rs", false),
    ] {
        app.detection.frameworks = false;
        let changes = changed(path, neruvik_watch::Entry::Gone);
        app.follow_manifests(&changes, &project.ctx);
        assert_eq!(app.detection.frameworks, expected, "{path}");
    }
    Ok(())
}
