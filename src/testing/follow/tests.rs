//! Runs of configurations with programs that write what the test says.

use super::*;

#[test]
fn other_commands_keep_their_plain_output() {
    let config = |program: &str, args: &str| RunConfig {
        program: program.into(),
        args: args.into(),
        ..RunConfig::default()
    };
    let root = tempfile::tempdir().expect("a directory");
    let runner = |program, args| {
        let plan = plan(root.path(), &config(program, args), &[]);
        plan.map(|plan| plan.runner)
    };
    for (program, args) in crate::runs::TEMPLATES.iter().map(|it| (it.1, it.2)) {
        let expected = match args {
            "vendor/bin/phpunit" => Some(Runner::Phpunit),
            "vendor/bin/codecept run" => Some(Runner::Codeception),
            "test" if program == "cargo" => Some(Runner::Cargo),
            "-m pytest" => Some(Runner::Pytest),
            "test ./..." => Some(Runner::Go),
            _ => None,
        };
        assert_eq!(runner(program, args), expected, "{program} {args}");
    }
    assert_eq!(runner("docker", "compose exec app cargo test"), None);
    assert_eq!(runner("composer", "test"), None);
}

/// The programs are shell scripts.
#[cfg(unix)]
mod with_scripts {
    use super::*;
    use crate::execution::{Console, RunId, State};
    use crate::testing::{Page, Status};
    use crate::{App, RunTarget};
    use std::fs;
    use std::time::{Duration, Instant};

    struct Project {
        app: App,
        ctx: Context,
        directory: tempfile::TempDir,
    }

    /// A project with these configurations, where `go` is a script.
    fn project(configs: &str, script: &str) -> Project {
        let directory = tempfile::tempdir().expect("a directory");
        let root = directory.path();
        fs::create_dir(root.join(".neruvik")).expect("a directory");
        let config = format!("{{\"run_configurations\": [{configs}]}}");
        fs::write(root.join(".neruvik/config.json"), config).expect("the settings");
        fs::create_dir(root.join("bin")).expect("a directory");
        let program = root.join("bin/go");
        fs::write(&program, format!("#!/bin/sh\n{script}")).expect("the program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("the mode");
        }
        crate::workspace::set_tools_dir(Some(root.join("bin")));
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.language_servers = false;
        app.open_project(root, &ctx);
        Project {
            app,
            ctx,
            directory,
        }
    }

    impl Project {
        fn launch(&mut self) -> RunId {
            self.app.launch_config(RunTarget::Configured(0), &self.ctx);
            self.shown()
        }

        fn shown(&self) -> RunId {
            self.app.execution.runs.shown().expect("a run").id
        }

        fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
            let limit = Instant::now() + Duration::from_secs(20);
            while !done(&self.app) {
                assert!(Instant::now() < limit, "{what}: {}", self.console().log());
                self.app.poll_programs(&self.ctx);
                self.app.poll_tests(&self.ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn ends(&mut self) {
            let id = self.shown();
            self.until("it ends", |app| {
                let tab = app.execution.runs.tab(id).expect("the run");
                let tests = tab.tests.as_ref();
                !tab.console.is_active() && tests.is_none_or(|tests| !tests.is_active())
            });
        }

        fn console(&self) -> &Console {
            &self.app.execution.runs.shown().expect("a run").console
        }

        fn tests(&self) -> &RunTests {
            let tab = self.app.execution.runs.shown().expect("a run");
            tab.tests.as_ref().expect("a run of tests")
        }

        fn statuses(&self) -> Vec<(String, Status)> {
            let cases = self.tests().list.cases.iter();
            cases
                .map(|case| (case.name().to_owned(), case.status))
                .collect()
        }
    }

    const CONFIG: &str = r#"{"name": "Unit", "program": "go", "args": "test ./... -count 1", "variables": "MARK=kept"}"#;

    fn event(action: &str, test: &str) -> String {
        format!("echo '{{\"Action\":\"{action}\",\"Package\":\"m\",\"Test\":\"{test}\"}}'\n")
    }

    #[test]
    fn a_run_has_its_results_and_a_readable_console() {
        let script = [
        "echo \"$MARK $*\" >&2\n".to_owned(),
        "case \"$*\" in *TestB*) ".to_owned(),
        [&event("run", "TestB"), &event("pass", "TestB"), "exit 0;; esac\n"].concat(),
        event("run", "TestA"),
        event("pass", "TestA"),
        event("run", "TestB"),
        "printf '%s\\n' '{\"Action\":\"output\",\"Package\":\"m\",\"Test\":\"TestB\",\"Output\":\"    b_test.go:3: no\\n\"}'\n".to_owned(),
        event("fail", "TestB"),
        "echo '{\"Action\":\"fail\",\"Package\":\"m\"}'\nexit 1\n".to_owned(),
    ]
    .concat();
        let mut project = project(CONFIG, &script);
        let first = project.launch();
        assert_eq!(project.tests().page(), Page::Tests);
        project.ends();
        let states = |b| {
            [
                ("TestA".to_owned(), Status::Passed),
                ("TestB".to_owned(), b),
            ]
        };
        assert_eq!(project.statuses(), states(Status::Failed));
        assert_eq!(project.tests().page(), Page::Tests);
        let log = project.console().log();
        assert!(log.contains("kept test -json ./... -count 1\n"), "{log}");
        assert!(log.contains("    b_test.go:3: no\n"), "{log}");
        assert!(!log.contains("Action"), "{log}");
        assert_eq!(project.console().state(), State::Failed);

        // Only the failed one runs again, in the same tab, and the other keeps its result.
        let failed = project.tests().list.failed();
        project.app.run_picked_again(first, failed, &project.ctx);
        project.ends();
        assert_eq!(project.app.execution.runs.tabs().len(), 1);
        assert_eq!(project.statuses(), states(Status::Passed));
        let log = project.console().log();
        assert!(log.contains("-run ^(TestB)$ m\n"), "{log}");
        assert_eq!(project.tests().list.progress(), (1, Some(1)));

        // A whole run starts from nothing, and has what only it told.
        let id = project.shown();
        project.app.run_again(id, &project.ctx);
        assert_eq!(project.statuses(), []);
        project.ends();
        assert_eq!(project.statuses(), states(Status::Failed));
    }

    #[test]
    fn without_any_result_the_console_has_the_reason() {
        let mut project = project(CONFIG, "echo 'does not compile' >&2\nexit 2\n");
        project.launch();
        project.ends();
        assert_eq!(project.tests().page(), Page::Console);
        assert!(project.console().log().contains("does not compile"));
        drop(project.directory);
    }

    #[test]
    fn a_stopped_run_keeps_what_it_told() {
        let script = [
            event("run", "TestA"),
            event("pass", "TestA"),
            event("run", "TestB"),
        ]
        .concat();
        let mut project = project(CONFIG, &format!("{script}exec sleep 60\n"));
        let id = project.launch();
        project.until("both came", |app| {
            let tab = app.execution.runs.tab(id).expect("the run");
            tab.tests.as_ref().is_some_and(|tests| {
                let last = tests.list.cases.last();
                last.is_some_and(|case| case.status == Status::Running)
                    && tests.list.cases.len() == 2
            })
        });
        project.app.execution.runs.stop_for_good(id);
        project.ends();
        let states = project.statuses();
        assert_eq!(states[0].1, Status::Passed);
        assert_eq!(states[1].1, Status::Unknown);
        assert!(project.tests().list.stopped);
        assert_eq!(project.tests().list.missing, 1);
        assert_eq!(project.console().state(), State::Stopped);
    }

    #[test]
    fn the_step_before_is_no_part_of_the_tests() {
        if crate::workspace::tool("make")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let config = CONFIG.replace("\"variables\"", "\"before\": \"prepare\", \"variables\"");
        let mut project = project(
            &config,
            &[event("run", "TestA"), event("pass", "TestA")].concat(),
        );
        let path = project.directory.path().join("Makefile");
        let line = event("pass", "TestMade");
        fs::write(&path, format!("prepare:\n\t@{line}broken:\n\t@exit 3\n")).expect("a Makefile");
        // `make` is not among the programs of the project.
        let make = project.directory.path().join("bin/make");
        std::os::unix::fs::symlink("/usr/bin/make", make).expect("a link");
        project.launch();
        project.ends();
        assert_eq!(project.statuses(), [("TestA".to_owned(), Status::Passed)]);
        assert!(project.console().log().contains("TestMade"));
    }
}
