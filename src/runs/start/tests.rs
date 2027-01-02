use super::*;
use crate::agent::FixLoop;
use crate::execution::State;
use crate::workspace::Settings;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);

/// A program that says so and then goes on.
fn long(name: &str) -> RunConfig {
    let (program, args) = if cfg!(windows) {
        ("cmd.exe", "/C echo up& ping -n 60 127.0.0.1")
    } else {
        ("sh", "-c 'echo up; exec sleep 60'")
    };
    RunConfig {
        name: name.into(),
        program: program.into(),
        args: args.into(),
        directory: ".".into(),
        ..RunConfig::default()
    }
}

/// One that writes a word and ends with this code.
fn short(name: &str, word: &str, code: i32) -> RunConfig {
    let (program, args) = if cfg!(windows) {
        ("cmd.exe", format!("/C echo {word}& exit {code}"))
    } else {
        ("sh", format!("-c 'echo {word}; exit {code}'"))
    };
    RunConfig {
        program: program.into(),
        args,
        ..long(name)
    }
}

struct Project {
    app: App,
    ctx: Context,
    directory: tempfile::TempDir,
}

fn project(configs: &[RunConfig]) -> Project {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(".neruvik")).unwrap();
    let settings = Settings {
        run_configurations: configs.to_vec(),
        ..Settings::default()
    };
    let path = directory.path().join(".neruvik/config.json");
    crate::workspace::write_json(&path, &settings).unwrap();
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.language_servers = false;
    app.open_project(directory.path(), &ctx);
    Project {
        app,
        ctx,
        directory,
    }
}

impl Project {
    fn launch(&mut self, index: usize) -> RunId {
        self.app
            .launch_config(RunTarget::Configured(index), &self.ctx);
        self.shown()
    }

    fn shown(&self) -> RunId {
        self.app.execution.runs.shown().unwrap().id
    }

    fn state(&self, id: RunId) -> Option<State> {
        let tab = self.app.execution.runs.tab(id);
        tab.map(|tab| tab.console.state())
    }

    fn log(&self, id: RunId) -> &str {
        let tab = self.app.execution.runs.tab(id);
        tab.map_or("", |tab| tab.console.log())
    }

    fn asks(&self) -> bool {
        self.app.execution.runs.asking.is_some()
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let limit = Instant::now() + LIMIT;
        while !done(self) {
            assert!(Instant::now() < limit, "{what}: {}", self.app.status);
            self.app.poll(&self.ctx);
            self.app.poll_leaving(&self.ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_server_goes_on_while_another_configuration_runs_and_ends() {
    let mut project = project(&[long("Server"), short("Tests", "tested", 0)]);
    let server = project.launch(0);
    let tests = project.launch(1);
    assert!(!project.asks());
    project.until("it ends", |p| p.state(tests) == Some(State::Passed));
    assert!(project.log(tests).contains("tested"));
    project.until("it is up", |p| p.log(server).contains("up"));
    assert_eq!(project.state(server), Some(State::Running));
    assert!(!project.log(server).contains("tested"));
    // One ends, and the project is looked at again.
    assert!(project.app.git.wanted);

    project.app.execution.runs.stop_for_good(server);
    project.until("it stops", |p| p.state(server) == Some(State::Stopped));
}

#[test]
fn a_running_configuration_restarts_after_a_question_and_only_once_it_ended() {
    let mut project = project(&[long("Server")]);
    let first = project.launch(0);
    project.launch(0);
    assert!(project.asks());
    // Neither a second click nor another configuration changes the question.
    project.launch(0);
    let ctx = project.ctx.clone();
    project.app.answer_restart(false, &ctx);
    assert!(!project.asks());
    assert_eq!(project.state(first), Some(State::Running));

    project.launch(0);
    project.app.answer_restart(true, &ctx);
    project.app.answer_restart(true, &ctx);
    assert_eq!(project.state(first), Some(State::Stopping));
    // While it is being stopped nothing starts, and nobody asks again.
    project.launch(0);
    assert!(!project.asks());
    assert_eq!(project.app.execution.runs.tabs().len(), 1);
    project.until("it starts again", |p| p.shown() != first);
    let second = project.shown();
    assert_eq!(project.state(second), Some(State::Running));
    assert_eq!(project.app.execution.runs.tabs().len(), 1);
}

#[test]
fn a_run_that_the_person_stopped_starts_again_without_a_question() {
    let mut project = project(&[long("Server")]);
    let first = project.launch(0);
    project.app.execution.runs.stop_for_good(first);
    project.launch(0);
    assert!(!project.asks());
    project.until("it starts again", |p| p.shown() != first);
}

#[test]
fn nothing_is_stopped_for_a_run_that_cannot_start() {
    let mut project = project(&[long("Server")]);
    let first = project.launch(0);
    project.app.workspace.as_mut().unwrap().runs[0].directory = "missing".into();
    project.launch(0);
    assert!(!project.asks());
    assert!(project.app.status.contains("missing"));
    assert_eq!(project.state(first), Some(State::Running));
}

#[test]
fn a_configuration_can_allow_several_runs() {
    let several = RunConfig {
        allow_several: true,
        ..long("Worker")
    };
    let mut project = project(&[several]);
    let first = project.launch(0);
    let second = project.launch(0);
    assert!(!project.asks() && first != second);
    project.app.execution.runs.stop_for_good(first);
    project.until("one stops", |p| p.state(first) == Some(State::Stopped));
    assert_eq!(project.state(second), Some(State::Running));
}

#[test]
fn run_again_takes_the_configuration_as_it_is_now_or_as_it_was() {
    let mut project = project(&[short("Tests", "before", 0)]);
    let first = project.launch(0);
    project.until("it ends", |p| p.state(first) == Some(State::Passed));
    let workspace = project.app.workspace.as_mut().unwrap();
    workspace.runs[0] = short("Tests", "after", 0);
    let ctx = project.ctx.clone();
    project.app.run_again(first, &ctx);
    let second = project.shown();
    project.until("it ends", |p| p.state(second) == Some(State::Passed));
    assert!(project.log(second).contains("after"));

    project.app.workspace.as_mut().unwrap().runs.clear();
    project.app.run_again(second, &ctx);
    let third = project.shown();
    project.until("it ends", |p| p.state(third) == Some(State::Passed));
    assert!(project.log(third).contains("after"));
    assert_eq!(project.app.execution.runs.tabs().len(), 1);
}

#[test]
fn the_terminal_runs_a_command_beside_the_runs() {
    let mut project = project(&[long("Server")]);
    let server = project.launch(0);
    let root = project.directory.path().to_path_buf();
    let variables = BTreeMap::new();
    let command = "echo shell_result";
    let job = crate::workspace::terminal(&root, command, &variables, &project.ctx);
    project.app.execution.terminal.start(job, command);
    project.until("it ends", |p| !p.app.execution.terminal.is_active());
    let log = project.app.execution.terminal.log();
    assert_eq!(log.trim(), "› echo shell_result\nshell_result");
    assert_eq!(project.state(server), Some(State::Running));
    assert!(!project.log(server).contains("shell_result"));
}

/// The fix loop as it is while a run of it goes.
fn fixing(project: &mut Project, index: usize) -> RunId {
    let config = project.app.workspace.as_ref().unwrap().runs[index].clone();
    let key = Key::Config(Chosen::of(&config));
    let mut start = Start::new(key.clone(), config.clone());
    start.fix = Some(FixLoop {
        key,
        config,
        run: None,
        attempt: 0,
        running: true,
        task: None,
    });
    let ctx = project.ctx.clone();
    project.app.start_run(start, &ctx);
    project.shown()
}

#[test]
fn the_fix_loop_goes_by_its_own_run() {
    let mut project = project(&[long("Server"), short("Tests", "tested", 1)]);
    let server = fixing(&mut project, 0);
    // Another run fails, and one could not start: neither is what the loop waits for.
    let tests = project.launch(1);
    project.until("it fails", |p| p.state(tests) == Some(State::Failed));
    let lost = crate::workspace::JobResult::TargetFailed("lost".into());
    let ctx = project.ctx.clone();
    project.app.run_finished(tests, &lost, false, &ctx);
    let fix = project.app.fix.as_ref().unwrap();
    assert!(fix.running && fix.run == Some(server) && fix.attempt == 0);
    assert!(project.app.agent_turns.is_empty());
    // A second loop does not take its place.
    project.app.task = 1;
    project.app.fix_current_run(&ctx);
    assert_eq!(project.app.fix.as_ref().unwrap().run, Some(server));

    // Stopping its run, also for a restart, ends it.
    project.launch(0);
    project.app.answer_restart(true, &ctx);
    project.until("it starts again", |p| p.state(server).is_none());
    assert!(project.app.fix.is_none());
    assert_eq!(project.app.status, t!("agent.fix.stopped", name = "Server"));
}

#[test]
fn a_loop_that_waits_for_a_restart_keeps_its_turn() {
    let mut project = project(&[long("Server"), short("Tests", "tested", 1)]);
    let tests = project.launch(1);
    project.until("it fails", |p| p.state(tests) == Some(State::Failed));
    let server = project.launch(0);
    fixing(&mut project, 0);
    assert!(project.asks() && project.app.fix.is_none());
    let ctx = project.ctx.clone();
    // While the question is open, and while the run is being stopped.
    project.app.fix_run(tests, &ctx);
    assert!(project.app.fix.is_none());
    project.app.answer_restart(true, &ctx);
    project.app.fix_run(tests, &ctx);
    assert!(project.app.fix.is_none() && project.app.agent_turns.is_empty());
    project.until("it starts again", |p| p.state(server).is_none());
    let fix = project.app.fix.as_ref().unwrap();
    assert_eq!(fix.config.name, "Server");
    assert_eq!(fix.run, Some(project.shown()));
}

#[test]
fn the_output_that_the_agent_repairs_is_kept() {
    let mut project = project(&[short("Tests", "first_output", 1)]);
    let first = project.launch(0);
    project.until("it fails", |p| p.state(first) == Some(State::Failed));
    let config = project.app.workspace.as_ref().unwrap().runs[0].clone();
    project.app.fix = Some(FixLoop {
        key: Key::Config(Chosen::of(&config)),
        config,
        run: Some(first),
        attempt: 1,
        running: false,
        task: None,
    });
    project.app.close_run(first);
    assert!(project.log(first).contains("first_output"));
    // Started by hand meanwhile: beside it.
    let second = project.launch(0);
    assert!(second != first && project.log(first).contains("first_output"));
}

#[test]
fn an_attached_output_stays_the_one_of_its_run() {
    let mut project = project(&[short("Tests", "first_output", 1)]);
    let first = project.launch(0);
    project.until("it fails", |p| p.state(first) == Some(State::Failed));
    project.app.agent_chips.push(crate::agent::Chip::Output {
        run: first,
        name: "Tests".into(),
        kept: None,
    });
    let workspace = project.app.workspace.as_mut().unwrap();
    workspace.runs[0] = short("Tests", "second_output", 1);
    let second = project.launch(0);
    project.until("it fails", |p| p.state(second) == Some(State::Failed));
    let runs = &project.app.execution.runs;
    let text = crate::agent::context(&project.app.agent_chips, |run| {
        Some(runs.tab(run)?.console.log())
    });
    assert!(text.contains("first_output"), "{text}");
    assert!(!text.contains("second_output"), "{text}");
}

#[test]
fn the_setting_for_several_runs_is_saved_only_when_it_is_on() {
    let mut config = long("Server");
    let text = serde_json::to_string(&config).unwrap();
    assert!(!text.contains("allow_several"), "{text}");
    config.allow_several = true;
    let text = serde_json::to_string(&config).unwrap();
    assert_eq!(serde_json::from_str::<RunConfig>(&text).unwrap(), config);
    // It is still the detected one, and stands for it in the list.
    let detected = RunConfig {
        detected: Some("npm:dev".into()),
        ..long("dev")
    };
    let list = crate::runs::compose(&[config], &[detected], &[]);
    assert_eq!(list.len(), 1);
}
