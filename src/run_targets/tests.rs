//! Runs with the example plugin of the SDK. They need `NERUVIK_QA_TARGETS_PLUGIN_DIR`, and pass
//! without it as the other tests with real workers do.

use super::*;
use crate::RunConfig;
#[cfg(unix)]
use crate::execution::State;
use crate::runs;
use crate::workspace::{Job, JobEvent, JobResult};
use neruvik_plugin_host::Status;
use plugins::Registry;
use std::time::{Duration, Instant};

const ID: &str = "example.run-target";
const LIMIT: Duration = Duration::from_secs(8);

struct Project {
    directory: tempfile::TempDir,
    registry: Registry,
    launcher: Launcher,
}

fn target(id: &str, kind: &str, settings: &[(&str, &str)]) -> Target {
    Target {
        saved: Saved {
            id: id.into(),
            name: id.into(),
            plugin: ID.into(),
            kind: kind.into(),
            kind_name: "Example".into(),
            settings: settings
                .iter()
                .map(|(field, value)| ((*field).into(), (*value).into()))
                .collect(),
            ..Saved::default()
        },
        ..Target::default()
    }
}

impl Project {
    fn new(targets: Vec<Target>) -> Option<Self> {
        std::env::var_os("NERUVIK_QA_TARGETS_PLUGIN_DIR")?;
        let directory = tempfile::tempdir().unwrap();
        let registry = Registry::default();
        let launcher = Launcher {
            targets,
            plugins: registry.plugins(),
            secrets: Secrets::in_memory(),
            ..Launcher::local(&dunce::canonicalize(directory.path()).unwrap())
        };
        Some(Self {
            directory,
            registry,
            launcher,
        })
    }

    fn launch(&self, config: &RunConfig) -> Result<Job, String> {
        let ctx = egui::Context::default();
        runs::launch(&self.launcher, config, &BTreeMap::new(), &[], &ctx).map(|run| run.job)
    }
}

fn config(target: &str, program: &str, args: &str) -> RunConfig {
    RunConfig {
        name: "Test".into(),
        program: program.into(),
        args: args.into(),
        directory: ".".into(),
        target: Some(target.into()),
        ..RunConfig::default()
    }
}

/// The output until the end, or until it contains `until`.
fn read(job: &Job, until: Option<&str>) -> (String, Option<JobResult>) {
    let mut output = String::new();
    loop {
        match job.events.recv_timeout(LIMIT).expect("an event in time") {
            JobEvent::Output(text) | JobEvent::Errors(text) => output.push_str(&text),
            JobEvent::Done(result) => return (output, Some(result)),
        }
        if until.is_some_and(|until| output.contains(until)) {
            return (output, None);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_configuration_runs_in_its_target_with_make_before_it() {
    let targets = vec![target("place", "wrapper", &[("profile", "second")])];
    let Some(mut project) = Project::new(targets) else {
        return;
    };
    let root = project.launcher.root.clone();
    std::fs::create_dir(root.join("sub")).unwrap();
    let local = &mut project.launcher.targets[0].local;
    local.values.insert("host".into(), "own.example".into());
    local.secrets.insert("token".into());
    let secrets = &project.launcher.secrets;
    secrets
        .write(
            &root,
            &project.launcher.targets[0].saved,
            "token",
            Some("hidden"),
        )
        .unwrap();
    let script =
        "-c 'echo $EXAMPLE_TARGET:$EXAMPLE_PROFILE:$EXAMPLE_HOST:$EXAMPLE_TOKEN:$OWN; pwd; exit 3'";
    let mut run = config("place", "sh", script);
    run.directory = "sub".into();
    run.variables = "OWN=mine".into();
    let (output, result) = read(&project.launch(&run).unwrap(), None);
    assert!(
        output.contains("wrapped:second:own.example:hidden:mine"),
        "{output}"
    );
    assert!(
        output.contains(&*root.join("sub").to_string_lossy()),
        "{output}"
    );
    assert!(output.starts_with("› wrapper run sh "), "{output}");
    let Some(JobResult::Exited(status)) = result else {
        panic!("{result:?}")
    };
    assert_eq!(status.code(), Some(3));

    if workspace_has_make() {
        let makefile = "prepare:\n\t@echo prepared-$$EXAMPLE_TARGET\n";
        std::fs::write(root.join("Makefile"), makefile).unwrap();
        run.before = "prepare".into();
        let (output, _) = read(&project.launch(&run).unwrap(), None);
        assert!(output.contains("prepared-wrapped"), "{output}");
    }
}

#[cfg(unix)]
fn workspace_has_make() -> bool {
    crate::workspace::find_tool("make")
}

#[cfg(unix)]
#[test]
fn stopping_ends_the_program_in_its_target() {
    let targets = vec![
        target("place", "wrapper", &[]),
        target("far", "relay", &[("through", "place")]),
    ];
    // The closer target says itself where it has the project: no pair of paths is needed.
    let Some(project) = Project::new(targets) else {
        return;
    };
    for id in ["place", "far"] {
        let run = config(id, "sh", "-c 'echo pid $$ up; exec sleep 60'");
        let job = project.launch(&run).unwrap();
        let (output, early) = read(&job, Some(" up\n"));
        assert_eq!(early, None, "{id}: {output}");
        let words = output.rsplit("pid ").next().unwrap();
        let pid: i32 = words.split(' ').next().unwrap().parse().unwrap();
        // SAFETY: signal 0 only asks whether the process is there.
        let alive = || unsafe { libc::kill(pid, 0) == 0 };
        assert!(alive());
        job.stop();
        let (output, result) = read(&job, None);
        assert_eq!(result, Some(JobResult::Stopped), "{output}");
        assert!(!output.contains(&*t!("targets.stop.may_run")), "{output}");
        let limit = Instant::now() + LIMIT;
        while alive() {
            assert!(Instant::now() < limit, "{id}: it still runs");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn a_failed_check_starts_nothing() {
    let Some(project) = Project::new(vec![target("place", "wrapper", &[("marker", "ready")])])
    else {
        return;
    };
    let run = config("place", "git", "--version");
    let (output, result) = read(&project.launch(&run).unwrap(), None);
    let expected = JobResult::NotStarted("place: The file ready is missing.".into());
    assert_eq!((output.as_str(), result), ("", Some(expected)));
    std::fs::write(project.directory.path().join("ready"), "").unwrap();
    let (output, result) = read(&project.launch(&run).unwrap(), None);
    assert!(output.contains("git version"), "{output}");
    assert!(result.is_some_and(|result| result.success()));
}

#[test]
fn a_crashed_plugin_starts_again_and_a_disabled_one_refuses() {
    let Some(mut project) = Project::new(vec![target("place", "wrapper", &[])]) else {
        return;
    };
    let kinds = project.launcher.plugins.kinds(ID, &Cancel::default());
    assert_eq!(kinds.unwrap()[0].id, "wrapper");
    let host = std::sync::Arc::clone(project.registry.host(ID).unwrap());
    let status = || host.lock().unwrap().status();
    let Status::Running { pid, .. } = status() else {
        panic!("{:?}", status())
    };
    let pid = pid.to_string();
    let killed = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid])
            .output()
    } else {
        std::process::Command::new("kill")
            .args(["-KILL", &pid])
            .output()
    };
    assert!(killed.unwrap().status.success());
    let run = config("place", "git", "--version");
    let (output, _) = read(&project.launch(&run).unwrap(), None);
    assert!(output.contains("git version"), "{output}");

    project.registry.configure(&[ID.into()]);
    project.launcher.plugins = project.registry.plugins();
    let refused = project.launch(&run).err().unwrap();
    let message = t!("targets.error.plugin_disabled", name = "Example targets");
    assert_eq!(refused, format!("place: {message}"));
    let refused = project.launch(&config("nowhere", "git", "--version")).err();
    assert_eq!(refused.as_deref(), Some(&*t!("targets.error.missing")));
}

#[test]
fn preparing_can_be_stopped() {
    let Some(project) = Project::new(vec![target("place", "wrapper", &[])]) else {
        return;
    };
    let job = project
        .launch(&config("place", "git", "--version"))
        .unwrap();
    job.stop();
    let (output, result) = read(&job, None);
    assert_eq!(result, Some(JobResult::Stopped), "{output}");
}

/// An app with one configuration in a target of the example plugin.
fn app(settings: &str, args: &str) -> Option<(crate::App, egui::Context, tempfile::TempDir)> {
    std::env::var_os("NERUVIK_QA_TARGETS_PLUGIN_DIR")?;
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join(".neruvik")).unwrap();
    let config = serde_json::json!({
        "run_configurations": [{"name": "Test", "program": "sh", "args": args, "target": "place"}],
        "run_targets": [{
            "id": "place", "name": "place", "plugin": ID, "kind": "wrapper",
            "settings": {"marker": settings},
        }],
    });
    let path = project.path().join(".neruvik/config.json");
    std::fs::write(path, config.to_string()).unwrap();
    let ctx = egui::Context::default();
    let mut app = crate::App::new(&ctx, None);
    app.recent_path = None;
    app.language_servers = false;
    app.open_project(project.path(), &ctx);
    Some((app, ctx, project))
}

/// The output of the shown run.
fn log(app: &crate::App) -> String {
    let shown = app.execution.runs.shown();
    shown.map_or_else(String::new, |tab| tab.console.log().to_owned())
}

/// Whether the panel offers to repair the project after the shown run.
fn blames_project(app: &crate::App) -> bool {
    let shown = app.execution.runs.shown();
    shown.is_some_and(|tab| tab.console.blames_project())
}

fn is_active(app: &crate::App) -> bool {
    app.execution.runs.going().next().is_some()
}

fn poll_until(app: &mut crate::App, ctx: &egui::Context, done: impl Fn(&crate::App) -> bool) {
    let limit = Instant::now() + LIMIT;
    while !done(app) {
        assert!(Instant::now() < limit, "{}", log(app));
        app.poll(ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn stopping_in_the_app_waits_for_the_target_and_reports_no_failure() {
    let Some((mut app, ctx, _project)) = app("", "-c 'echo up; exec sleep 60'") else {
        return;
    };
    app.launch_config(crate::RunTarget::Configured(0), &ctx);
    poll_until(&mut app, &ctx, |app| log(app).contains("\nup"));
    let id = app.execution.runs.shown().unwrap().id;
    app.execution.runs.stop_for_good(id);
    assert!(is_active(&app), "it is being ended there");
    poll_until(&mut app, &ctx, |app| !is_active(app));
    assert!(
        log(&app).contains(&*t!("job.stopped_sentence")),
        "{}",
        log(&app)
    );
    assert!(app.execution.runs.is(id, State::Stopped));
    assert!(!blames_project(&app));
}

#[cfg(unix)]
#[test]
fn two_runs_in_one_target_end_apart_and_go_on_without_its_plugin() {
    let Some((mut app, ctx, _project)) = app("", "-c 'echo pid $$; exec sleep 60'") else {
        return;
    };
    let workspace = app.workspace.as_mut().unwrap();
    workspace.settings.run_configurations[0].allow_several = true;
    app.recompose_runs();
    let pid = |app: &crate::App| {
        let log = log(app);
        let found = log.lines().find_map(|row| row.strip_prefix("pid "));
        found.map(str::to_owned)
    };
    let mut started = Vec::new();
    for _ in 0..2 {
        app.launch_config(crate::RunTarget::Configured(0), &ctx);
        poll_until(&mut app, &ctx, |app| pid(app).is_some());
        started.push((app.execution.runs.shown().unwrap().id, pid(&app).unwrap()));
    }
    let runs = |pid: &str| {
        let mut kill = std::process::Command::new("kill");
        kill.args(["-0", pid]).output().unwrap().status.success()
    };
    let (one, two) = (&started[0], &started[1]);
    assert_ne!(one.1, two.1);
    assert!(runs(&one.1) && runs(&two.1), "{started:?} {}", log(&app));
    // The plugin is gone: neither notices it, and both can be stopped.
    app.target_plugins.stop();
    app.execution.runs.stop_for_good(one.0);
    poll_until(&mut app, &ctx, |app| {
        app.execution.runs.is(one.0, State::Stopped)
    });
    assert!(!runs(&one.1), "it ended in the target too");
    assert!(app.execution.runs.is(two.0, State::Running) && runs(&two.1));
    app.shutdown();
    assert!(!runs(&two.1));
}

#[cfg(unix)]
#[test]
fn the_output_leads_to_files_by_the_target_as_it_was() {
    let Some((mut app, ctx, project)) = app("", "-c 'echo at $PWD/a.txt:2; echo b.txt:1'") else {
        return;
    };
    std::fs::write(project.path().join("a.txt"), "one\ntwo\n").unwrap();
    app.launch_config(crate::RunTarget::Configured(0), &ctx);
    // Changed or deleted while the program runs.
    app.run_targets.clear();
    poll_until(&mut app, &ctx, |app| !is_active(app));
    let log = log(&app);
    let row = log.lines().find(|row| row.starts_with("at ")).unwrap();
    let limit = Instant::now() + LIMIT;
    let file = loop {
        app.poll(&ctx);
        let links = app
            .execution
            .runs
            .shown_mut()
            .unwrap()
            .console
            .linked()
            .1
            .unwrap();
        if let Some(link) = links.of(row).and_then(|links| links.first().cloned()) {
            break link.file;
        }
        assert!(Instant::now() < limit, "{log}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(file, "a.txt");

    // The output of another project does not stay.
    let other = tempfile::tempdir().unwrap();
    app.open_project(other.path(), &ctx);
    assert!(app.execution.runs.tabs().is_empty());
}

#[test]
fn the_fix_loop_ends_when_the_target_is_not_ready() {
    let Some((mut app, ctx, _project)) = app("ready", "-c true") else {
        return;
    };
    app.fix_current_run(&ctx);
    assert!(app.fix.is_some() && is_active(&app));
    poll_until(&mut app, &ctx, |app| app.fix.is_none());
    assert_eq!(app.status, "place: The file ready is missing.");
    assert!(app.agent_job.is_none() && app.agent_turns.is_empty());
    assert!(!blames_project(&app));
}

#[test]
fn the_fix_loop_does_not_run_again_after_a_lost_connection() {
    let Some((mut app, ctx, _project)) = app("", "-c true") else {
        return;
    };
    app.fix_current_run(&ctx);
    assert!(app.fix.is_some());
    let id = app.execution.runs.shown().unwrap().id;
    app.run_finished(
        id,
        &JobResult::TargetFailed("The connection was lost.".into()),
        false,
        &ctx,
    );
    assert!(app.fix.is_none() && !blames_project(&app));
    assert_eq!(app.status, "The connection was lost.");
    assert!(app.agent_job.is_none() && app.agent_turns.is_empty());
}

#[test]
fn a_missing_client_of_a_target_is_not_the_projects_fault() {
    let step = Step {
        label: None,
        work: Work::Prepare(Box::new(|_| {
            Ok(Prepared {
                target: "place".into(),
                label: "docker exec".into(),
                program: std::process::Command::new("neruvik-no-such-client").into(),
                stops: process::Stops::default(),
                exits: Vec::new(),
            })
        })),
    };
    let job = crate::workspace::run_prepared(vec![step], &egui::Context::default());
    let (_, result) = read(&job, None);
    let Some(JobResult::NotStarted(message)) = result else {
        panic!("{result:?}")
    };
    assert!(
        message.starts_with("place: neruvik-no-such-client: "),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn an_exit_code_of_a_target_is_explained_after_the_output() {
    let step = |code: i32| Step {
        label: None,
        work: Work::Prepare(Box::new(move |_| {
            let mut command = std::process::Command::new("sh");
            command.args(["-c", &format!("echo printed; exit {code}")]);
            Ok(Prepared {
                target: "place".into(),
                label: "docker exec".into(),
                program: command.into(),
                stops: process::Stops::default(),
                exits: vec![neruvik_plugin_api::targets::Exit {
                    code: 127,
                    message: "There is no such program there.".into(),
                    stderr: String::new(),
                    client: false,
                }],
            })
        })),
    };
    for (code, explained) in [(127, true), (1, false), (0, false)] {
        let job = crate::workspace::run_prepared(vec![step(code)], &egui::Context::default());
        let (output, _) = read(&job, None);
        let note = "printed\n\n› There is no such program there.\n";
        assert_eq!(output.ends_with(note), explained, "{code}: {output}");
    }
}

#[cfg(unix)]
#[test]
fn a_lost_connection_is_told_from_a_program_with_the_same_exit_code() {
    let step = |error: &'static str| Step {
        label: None,
        work: Work::Prepare(Box::new(move |_| {
            let mut command = std::process::Command::new("sh");
            command.args(["-c", "cat; echo \"$0\" >&2; exit 255", error]);
            let exit = |message: &str, stderr: &str| neruvik_plugin_api::targets::Exit {
                code: 255,
                message: message.into(),
                stderr: stderr.into(),
                client: false,
            };
            Ok(Prepared {
                target: "place".into(),
                label: "ssh".into(),
                program: process::Program {
                    command,
                    input: "from the input\n".into(),
                    utf16: false,
                    tail: false,
                },
                stops: process::Stops::default(),
                exits: vec![
                    exit("No connection.", "connect to host"),
                    exit("Lost.", "closed by remote host"),
                ],
            })
        })),
    };
    for (error, note) in [
        ("Connection to a closed by remote host.", Some("Lost.")),
        ("PHP Fatal error", None),
    ] {
        let job = crate::workspace::run_prepared(vec![step(error)], &egui::Context::default());
        let (output, result) = read(&job, None);
        assert!(output.contains("from the input\n") && !output.contains("› Lost"));
        match note {
            Some(note) => assert_eq!(result, Some(JobResult::TargetFailed(note.into()))),
            None => assert!(matches!(result, Some(JobResult::Exited(_))), "{result:?}"),
        }
    }
}

/// A worker that always dies, and then one that answers in its place.
#[cfg(unix)]
#[test]
fn a_target_whose_plugin_dies_is_only_shown_until_it_answers_again() {
    use neruvik_plugin_api::{Identity, VERSION, targets::CAPABILITY};
    let Some(workers) = std::env::var_os("NERUVIK_QA_TARGETS_PLUGIN_DIR").map(PathBuf::from) else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let name = "neruvik-example-target";
    let manifest = format!("{name}.json");
    std::fs::copy(workers.join(&manifest), directory.path().join(manifest)).unwrap();
    let program = directory.path().join(name);
    std::os::unix::fs::symlink("neruvik-worker", &program).unwrap();
    let worker = directory.path().join("neruvik-worker");
    std::fs::write(&worker, "#!/bin/sh\nexit 1\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&worker, mode).unwrap();
    let identity = Identity {
        id: ID.into(),
        protocol_version: VERSION,
        capabilities: vec![CAPABILITY.into()],
    };
    let registration = neruvik_plugin_host::BundledPlugin::new(name, identity);
    let directory = directory.path().to_path_buf();
    let host = neruvik_plugin_host::Host::installed_bundled_at(registration, directory);
    let registry = Registry::with(ID, host);
    let launcher = Launcher {
        targets: vec![target("place", "wrapper", &[("profile", "second")])],
        plugins: registry.plugins(),
        ..Launcher::local(&std::env::temp_dir())
    };
    let ctx = egui::Context::default();
    let mut session = session::Session::default();
    let wait = |session: &mut session::Session, done: fn(&session::Look) -> bool| {
        let limit = Instant::now() + LIMIT;
        while !session.look("place").is_some_and(done) {
            assert!(Instant::now() < limit);
            session.poll(&launcher.plugins, &ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    session.poll(&launcher.plugins, &ctx);
    session.open("place", launcher.clone(), &ctx);
    wait(&mut session, session::Look::unknown);
    // Its check waits for the settings, and stays the one that the person asked for.
    std::fs::remove_file(&worker).unwrap();
    std::fs::copy(workers.join(name), &worker).unwrap();
    session
        .look_mut("place")
        .check_again("place", launcher.clone(), &ctx);
    let limit = Instant::now() + LIMIT;
    let asker = loop {
        assert!(Instant::now() < limit);
        let news = session.poll(&launcher.plugins, &ctx).pop();
        if let Some(asker) = news.and_then(|(_, news)| news.check) {
            break asker;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(asker, session::Asker::Person);
    let look = session.look("place").unwrap();
    assert!(look.form.is_some() && !look.unknown());
}

/// What the plugin answered until it is done, as the trigger and whether it set the directory.
fn answers(
    session: &mut session::Session,
    launcher: &Launcher,
    ctx: &egui::Context,
) -> Vec<(session::Trigger, bool)> {
    let limit = Instant::now() + LIMIT;
    let mut answers = Vec::new();
    while session.look("place").is_some_and(session::Look::loading) {
        assert!(Instant::now() < limit);
        for (id, news) in session.poll(&launcher.plugins, ctx) {
            if let Some(answer) = news.answer.filter(|answer| answer.done) {
                let form = answer.forms.last().and_then(|form| form.view.as_ref());
                let set = form.is_some_and(|view| view.set.contains_key("folder"));
                answers.push((answer.trigger, set));
            }
            if session.look(&id).is_some_and(session::Look::idles) {
                session.look_mut(&id).go_on(&id, launcher.clone(), ctx);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    answers
}

#[test]
fn no_change_is_lost_and_an_action_goes_on_to_its_end() {
    use session::Trigger;
    let mode = [("mode", "second")];
    let Some(project) = Project::new(vec![target("place", "showcase", &mode)]) else {
        return;
    };
    let (launcher, ctx) = (&project.launcher, egui::Context::default());
    let mut session = session::Session::default();
    session.poll(&launcher.plugins, &ctx);
    let changed = |field: &str| Trigger::Changed(field.into());
    let start = Trigger::Action("start".into());
    let mut ask = |triggers: &[Trigger]| {
        for trigger in triggers {
            let look = session.look_mut("place");
            look.ask("place", launcher.clone(), trigger.clone(), &ctx);
        }
        answers(&mut session, launcher, &ctx)
    };
    // The list takes a while, so the second question comes before the answer to the first one.
    assert_eq!(
        ask(&[Trigger::Shown, changed("mode"), changed("folder")]),
        [(changed("mode"), true), (changed("folder"), false)]
    );
    assert_eq!(
        ask(&[start.clone(), changed("folder"), changed("folder")]),
        [(start, true), (changed("folder"), false)]
    );
}

/// Runs through a real `ssh` in containers of the engine there:
///
/// `NERUVIK_TEST_THROUGH="host /directory" NERUVIK_QA_TARGETS_PLUGIN_DIR=target/debug
/// cargo test --bin neruvik through_ssh -- --ignored`
///
/// The `ssh` of this computer logs in to the host without a question. The directory is there, with
/// anything in it, and the image `alpine:latest`.
#[cfg(unix)]
#[test]
#[ignore = "needs an SSH server with Docker"]
fn containers_run_and_stop_through_ssh() {
    let place = std::env::var("NERUVIK_TEST_THROUGH").expect("NERUVIK_TEST_THROUGH has the host");
    let (host, directory) = place.split_once(' ').expect("a host and a directory");
    let there = |command: &str| {
        let output = std::process::Command::new("ssh")
            .args([host, command])
            .output();
        String::from_utf8(output.unwrap().stdout).unwrap()
    };
    let named = |id: &str, plugin: &str, kind: &str, settings: &[(&str, &str)]| {
        let mut target = target(id, kind, settings);
        target.saved.plugin = plugin.into();
        target
    };
    let server = [("directory", directory)];
    let new = [
        ("through", "host"),
        ("mode", "new"),
        ("image", "alpine:latest"),
        ("directory", "/app"),
    ];
    let mut server = named("host", "neruvik.ssh", "ssh", &server);
    // As the person entered it on this computer.
    server.local.values = BTreeMap::from([("host".into(), host.into())]);
    let new = named("new", "neruvik.docker", "docker", &new);
    let project = Project::new(vec![server, new]);
    let project = project.expect("NERUVIK_QA_TARGETS_PLUGIN_DIR has the plugins");
    let wait = |job: &Job, until: Option<&str>| {
        let (mut output, end) = (String::new(), Instant::now() + Duration::from_mins(1));
        while Instant::now() < end {
            match job.events.recv_timeout(Duration::from_secs(30)).unwrap() {
                JobEvent::Output(text) | JobEvent::Errors(text) => output.push_str(&text),
                JobEvent::Done(result) => return (output, Some(result)),
            }
            if until.is_some_and(|until| output.contains(until)) {
                return (output, None);
            }
        }
        panic!("{output}")
    };

    // The directory of the host is mounted, not that of this computer.
    let script = r#"-c 'pwd; ls -A | wc -l; echo "[$1][$NAME]"; exit 3' sh "it's $HOME""#;
    let mut run = config("new", "sh", script);
    run.variables = "NAME=a b".into();
    let (output, result) = wait(&project.launch(&run).unwrap(), None);
    let files = there(&format!("ls -A '{directory}' | wc -l"));
    let expected = format!("/app\n{}\n[it's $HOME][a b]", files.trim());
    assert!(output.contains(&expected), "{expected}: {output}");
    let Some(JobResult::Exited(status)) = result else {
        panic!("{result:?}: {output}")
    };
    assert_eq!(status.code(), Some(3));

    // At any moment: while the container is being made, and while its program runs.
    let run = config("new", "sh", "-c 'trap \"\" HUP; echo up; sleep 300'");
    for moment in [None, Some(300), Some(450), Some(600), Some(900)] {
        let job = project.launch(&run).unwrap();
        match moment {
            None => assert_eq!(wait(&job, Some("\nup\n")).1, None),
            Some(time) => std::thread::sleep(Duration::from_millis(time)),
        }
        let asked = Instant::now();
        job.stop();
        let (output, result) = wait(&job, None);
        assert_eq!(result, Some(JobResult::Stopped), "{moment:?}: {output}");
        assert!(!output.contains(&*t!("targets.stop.may_run")), "{output}");
        println!("{moment:?}: stopped in {:?}", asked.elapsed());
        let left =
            "docker ps -a --filter ancestor=alpine:latest --format '{{.Names}} {{.Command}}'";
        let left = there(left);
        assert!(!left.contains("trap"), "{moment:?}: {left}");
    }
}
