use super::*;
use neruvik_plugin_sdk::targets::{Os, Place, ProbeResult, Value};
use neruvik_plugin_sdk::ui::{Input, Options};
use std::collections::BTreeMap;

const CONTEXTS: &str = concat!(
    r#"{"Current":true,"DockerEndpoint":"unix:///var/run/docker.sock","Name":"default"}"#,
    "\n",
    r#"{"Current":false,"DockerEndpoint":"ssh://ada@build","Name":"build"}"#,
);

fn exited(code: i32, stdout: &str, stderr: &str) -> Outcome {
    Outcome::Exited {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

/// An engine with the container `app`, which has the project at `/app`.
fn engine(line: &str) -> Outcome {
    let word = |word: &str| line.split(' ').any(|other| other == word);
    if word("ls") && word("context") {
        return exited(0, CONTEXTS, "");
    }
    if word("version") {
        return exited(0, r#"{"Server":{"Version":"29.1.0"}}"#, "");
    }
    if word("ps") {
        let names = concat!(r#"{"Names":"web/db,app"}"#, "\n", r#"{"Names":"other"}"#);
        return exited(0, names, "");
    }
    if word("network") {
        let known = r#"{"Name":"shop_default","Driver":"bridge"}"#;
        return if word("nowhere") {
            exited(1, "[]", "")
        } else {
            exited(0, known, "")
        };
    }
    if word("inspect") {
        let facts = r#"{"status":"running","directory":"/srv","mounts":[{"Type":"bind","Source":"/home/ada/shop","Destination":"/app"}]}"#;
        return exited(0, facts, "");
    }
    assert!(line.contains(" exec "), "{line}");
    exited(0, "", "")
}

fn target(settings: &[(&str, &str)]) -> Target {
    Target {
        kind: KIND.into(),
        settings: settings
            .iter()
            .map(|(field, value)| ((*field).to_owned(), (*value).to_owned()))
            .collect(),
        place: Place {
            root: Some("/home/ada/shop".into()),
            os: Some(Os::Linux),
            ..Place::default()
        },
        locale: "en".into(),
        ..Target::default()
    }
}

const RUNS_IN_APP: &[(&str, &str)] = &[(CONTAINER, "app"), (USER, "www-data"), (DIRECTORY, "/app")];
const RUNS_NEW: &[(&str, &str)] = &[
    (MODE, NEW),
    (IMAGE, "php:8.4-cli"),
    (USER, "1000:1000"),
    (DIRECTORY, "/app"),
    (NETWORK, "shop_default"),
];

/// Runs the probes as Neruvik does.
fn settle<T>(
    target: &mut Target,
    engine: impl Fn(&str) -> Outcome,
    mut ask: impl FnMut(&Target) -> Result<T, Vec<Probe>>,
) -> T {
    for _ in 0..8 {
        let probes = match ask(target) {
            Ok(done) => return done,
            Err(probes) => probes,
        };
        assert_ne!(probes, []);
        for probe in probes {
            assert!(!probe.effect);
            assert!(target.result(&probe.id).is_none(), "{} again", probe.id);
            target.results.push(ProbeResult {
                outcome: engine(&line(&probe.command)),
                id: probe.id,
            });
        }
    }
    panic!("it keeps asking");
}

fn line(command: &Command) -> String {
    format!("{} {}", command.program, command.args.join(" "))
}

fn request(settings: &[(&str, &str)]) -> CommandRequest {
    CommandRequest {
        target: target(settings),
        run: "5f0c".into(),
        program: "php".into(),
        args: vec!["-r".into(), "echo 'é $x';\n".into()],
        directory: Directory::Project(".".into()),
        variables: BTreeMap::from([("APP_ENV".into(), "secret value".into())]),
        paths: Vec::new(),
        preview: false,
        asked: true,
    }
}

fn command_with(
    mut request: CommandRequest,
    engine: impl Fn(&str) -> Outcome,
) -> Result<Launch, String> {
    let mut target = std::mem::take(&mut request.target);
    settle(&mut target, engine, |target| {
        request.target = target.clone();
        match Docker.command(&request) {
            CommandReply::Probes { probes } => Err(probes),
            CommandReply::Launch(launch) => Ok(Ok(launch)),
            CommandReply::Failed { message } => Ok(Err(message)),
        }
    })
}

fn command(request: CommandRequest) -> Result<Launch, String> {
    command_with(request, engine)
}

fn check_with(
    settings: &[(&str, &str)],
    engine: impl Fn(&str) -> Outcome,
) -> Result<String, String> {
    settle(&mut target(settings), engine, |target| {
        let target = target.clone();
        match Docker.check(&CheckRequest {
            target,
            asked: false,
        }) {
            Check::Probes { probes } => Err(probes),
            Check::Ok { detail } => Ok(Ok(detail)),
            Check::Failed { message, .. } => Ok(Err(message)),
        }
    })
}

fn form(target: Target, changed: Option<&str>) -> (Form, Form) {
    let mut first = None;
    let mut target = target;
    let last = settle(&mut target, engine, |target| {
        let request = FormRequest {
            target: target.clone(),
            changed: changed.map(str::to_owned),
            action: None,
        };
        let form = Docker.form(&request).expect("a form");
        assert!(form.is_valid());
        first.get_or_insert_with(|| form.clone());
        if form.probes.is_empty() {
            Ok(form)
        } else {
            Err(form.probes)
        }
    });
    (first.expect("a form"), last)
}

fn input(form: &Form, id: &str) -> Input {
    let view = form.view.as_ref().expect("a view");
    let control = view.controls().find(|control| control.id == id);
    let field = control.and_then(|control| control.field());
    field
        .unwrap_or_else(|| panic!("no field {id}"))
        .input
        .clone()
}

fn error(form: &Form, id: &str) -> String {
    let view = form.view.as_ref().expect("a view");
    let control = view.controls().find(|control| control.id == id);
    control
        .and_then(|control| control.field())
        .expect("a field")
        .error
        .clone()
}

fn texts(key: &str, name: &str) -> String {
    t!(key, locale = "en", name = name).into_owned()
}

#[test]
fn a_program_in_a_running_container_is_marked_and_shown_without_the_mark() {
    let launch = command(request(RUNS_IN_APP)).unwrap();
    let code = "echo 'é $x';\n";
    assert_eq!(
        launch.command.args,
        [
            "exec",
            "-u",
            "www-data",
            "-w",
            "/app",
            "-e",
            "NERUVIK_RUN_5f0c=1",
            "-e",
            "APP_ENV",
            "app",
            "php",
            "-r",
            code,
        ]
    );
    let value = &launch.command.variables["APP_ENV"];
    assert_eq!(value, &Value::Text("secret value".into()));
    assert_eq!(
        launch.display,
        [
            "docker", "exec", "-u", "www-data", "-w", "/app", "-e", "APP_ENV", "app", "php", "-r",
            code,
        ]
    );
    for (command, none) in [(&launch.stop[0], "1"), (&launch.cleanup[0], "0")] {
        assert_eq!(command.args[..5], ["exec", "-u", "www-data", "app", "sh"]);
        assert_eq!(command.args[command.args.len() - 2..], ["5f0c", none]);
    }
    let codes: Vec<i32> = launch.exits.iter().map(|exit| exit.code).collect();
    assert_eq!(codes, [126, 127]);
}

#[test]
fn a_new_container_has_the_project_and_is_ended_by_its_name() {
    let launch = command(request(RUNS_NEW)).unwrap();
    let mount = "type=bind,source=/home/ada/shop,target=/app";
    let options = [
        "run",
        "--rm",
        "--init",
        "--mount",
        mount,
        "--network",
        "shop_default",
        "-u",
        "1000:1000",
        "-w",
        "/app",
    ];
    assert_eq!(launch.command.args[..11], options);
    assert_eq!(
        launch.command.args[11..16],
        ["--name", "neruvik-5f0c", "-e", "APP_ENV", "php:8.4-cli"]
    );
    assert_eq!(launch.display[1..12], options);
    assert_eq!(
        launch.display[12..16],
        ["-e", "APP_ENV", "php:8.4-cli", "php"]
    );
    // `docker stop` succeeds for a container that is made and not started, which `top` does not.
    let lines = |commands: &[Command]| commands.iter().map(line).collect::<Vec<_>>();
    assert_eq!(
        lines(&launch.stop),
        ["docker top neruvik-5f0c", "docker stop -t 3 neruvik-5f0c"]
    );
    let wait = |time| format!("docker events --until {time} --filter container=neruvik-5f0c");
    let removal = "docker rm -f -v neruvik-5f0c".to_owned();
    assert_eq!(
        lines(&launch.cleanup),
        [wait("-3s"), removal.clone(), wait("-6s"), removal]
    );

    let mut kept = request(RUNS_NEW);
    kept.target.settings.insert(REMOVE.into(), "false".into());
    let launch = command(kept).unwrap();
    assert!(!launch.command.args.contains(&"--rm".to_owned()));
    assert!(
        launch.cleanup.is_empty() && launch.stop.len() == 1,
        "a container to keep is not removed"
    );
}

#[test]
fn a_project_that_docker_cannot_see_is_an_error_and_not_an_empty_mount() {
    let mut nowhere = request(RUNS_NEW);
    nowhere.target.place.root = None;
    let message = command(nowhere).unwrap_err();
    assert_eq!(message, texts("docker.error.no_root", ""));

    // An engine elsewhere has no files of this place at all, which the form says.
    let mut remote = request(RUNS_NEW);
    remote
        .target
        .settings
        .insert(client::CONTEXT.into(), "build".into());
    let (_, shown) = form(remote.target.clone(), None);
    assert_eq!(shown.paths, []);
    let view = shown.view.expect("a view");
    let context = view
        .controls()
        .find(|control| control.id == client::CONTEXT);
    let note = &context
        .and_then(|control| control.field())
        .expect("a field")
        .description;
    assert_eq!(*note, texts("docker.context.remote", ""));
    let launch = command(remote).unwrap();
    assert_eq!(launch.command.args[..3], ["--context", "build", "run"]);
    assert!(!line(&launch.command).contains("mount"));
    assert!(
        launch
            .stop
            .iter()
            .chain(&launch.cleanup)
            .all(|command| { command.args[..2] == ["--context", "build"] })
    );
}

#[test]
fn a_mount_keeps_drives_commas_and_quotes() {
    let mut windows = request(RUNS_NEW);
    windows.target.place.os = Some(Os::Windows);
    windows.target.place.root = Some(r"C:\Users\Ada É\shop".into());
    let launch = command(windows).unwrap();
    let mount = r"type=bind,source=C:\Users\Ada É\shop,target=/app";
    assert_eq!(launch.command.args[4], mount);

    let mut strange = request(RUNS_NEW);
    strange.target.place.root = Some(r#"/home/a,b "c""#.into());
    let launch = command(strange).unwrap();
    let mount = r#"type=bind,"source=/home/a,b ""c""",target=/app"#;
    assert_eq!(launch.command.args[4], mount);
}

#[test]
fn directories_follow_the_pairs_and_then_the_directory_of_the_target() {
    let pair = |project: &str, target: &str| PathPair {
        project: project.into(),
        target: target.into(),
        ..PathPair::default()
    };
    let start = |settings: &[(&str, &str)], paths: &[PathPair], directory: Directory| {
        let mut request = request(settings);
        (request.paths, request.directory) = (paths.to_vec(), directory);
        let launch = command(request)?;
        let args = launch.command.args;
        let at = args.iter().position(|arg| arg == "-w");
        Ok::<_, String>(at.map(|at| args[at + 1].clone()))
    };
    let project = |path: &str| Directory::Project(path.into());
    let pairs = [pair(".", "/code"), pair("web", "/web")];
    let bare = &[(CONTAINER, "app")][..];
    let some = |path: &str| Ok(Some(path.to_owned()));
    assert_eq!(start(RUNS_IN_APP, &pairs, project(".")), some("/app"));
    assert_eq!(
        start(RUNS_IN_APP, &pairs, project("web/js")),
        some("/web/js")
    );
    assert_eq!(start(RUNS_IN_APP, &[], project("web")), some("/app/web"));
    assert_eq!(start(bare, &pairs, project("./")), some("/code"));
    assert_eq!(start(bare, &[], project(".")), Ok(None));
    assert_eq!(start(bare, &[], Directory::Any), Ok(None));
    assert_eq!(
        start(bare, &[], Directory::Absolute("/x".into())),
        some("/x")
    );
    assert!(
        start(bare, &[], project("web"))
            .unwrap_err()
            .contains("web")
    );
    // A new container has the project only where it is mounted.
    assert_eq!(start(RUNS_NEW, &pairs, project("web")), some("/app/web"));
}

#[test]
fn values_that_could_be_options_or_do_not_fit_are_refused() {
    let with = |settings: &[(&str, &str)], field: &str, value: &str| {
        let mut target = target(settings);
        target.settings.insert(field.into(), value.into());
        target
    };
    let option = texts("docker.error.option", "");
    let cases = [
        (
            RUNS_IN_APP,
            client::CONTEXT,
            "--host=tcp://x",
            option.clone(),
        ),
        (RUNS_IN_APP, CONTAINER, "--privileged", option.clone()),
        (RUNS_IN_APP, USER, "-t", option.clone()),
        (RUNS_NEW, IMAGE, "--privileged", option.clone()),
        (RUNS_NEW, NETWORK, "--privileged", option),
        (
            RUNS_NEW,
            DIRECTORY,
            "app",
            texts("docker.error.directory", ""),
        ),
        (
            RUNS_NEW,
            DIRECTORY,
            "/",
            texts("docker.error.no_directory", ""),
        ),
        (RUNS_NEW, IMAGE, "php 8", texts("docker.error.image", "")),
    ];
    for (settings, field, value, expected) in cases {
        let target = with(settings, field, value);
        let asked = CheckRequest {
            asked: false,
            target: target.clone(),
        };
        // Nothing is asked with such a value.
        let Check::Failed { message, .. } = Docker.check(&asked) else {
            panic!("{field}={value}")
        };
        assert_eq!(message, expected, "{field}={value}");
        let mut request = request(settings);
        request.target = target.clone();
        assert_eq!(command(request), Err(expected.clone()));
        let (first, last) = form(target, None);
        assert_eq!(error(&last, field), expected, "{field}={value}");
        assert!(first.probes.iter().all(|probe| {
            field == client::CONTEXT || !probe.command.args.contains(&value.to_owned())
        }));
    }
    for (settings, field, key) in [
        (RUNS_IN_APP, CONTAINER, "docker.error.no_container"),
        (RUNS_NEW, IMAGE, "docker.error.no_image"),
        (RUNS_NEW, DIRECTORY, "docker.error.no_directory"),
    ] {
        let target = with(settings, field, "");
        let asked = CheckRequest {
            asked: false,
            target: target.clone(),
        };
        let Check::Failed { message, .. } = Docker.check(&asked) else {
            panic!("{field}")
        };
        assert_eq!(message, texts(key, ""));
        assert_eq!(error(&form(target, None).1, field), "", "it is only empty");
    }
}

#[test]
fn a_check_tells_what_is_wrong_with_a_container() {
    assert_eq!(check_with(RUNS_IN_APP, engine), Ok("Docker 29.1.0".into()));
    let with = |word: &'static str, outcome: Outcome| {
        check_with(RUNS_IN_APP, move |line| {
            if line.split(' ').any(|other| other == word) {
                outcome.clone()
            } else {
                engine(line)
            }
        })
        .unwrap_err()
    };
    let state = |status: &str| exited(0, &format!(r#"{{"status":"{status}","mounts":null}}"#), "");
    for (status, key) in [
        ("exited", "docker.error.stopped"),
        ("created", "docker.error.stopped"),
        ("paused", "docker.error.paused"),
        ("restarting", "docker.error.restarting"),
    ] {
        assert_eq!(
            with("inspect", state(status)),
            texts(key, "app"),
            "{status}"
        );
    }
    let absent = exited(1, "", "Error response from daemon: No such container: app");
    assert_eq!(with("inspect", absent), texts("docker.error.gone", "app"));
    let refused = |code, stderr: &str| with("exec", exited(code, "", stderr));
    let shell = texts("docker.error.shell", "app");
    assert_eq!(
        refused(127, "exec: \"sh\": executable file not found"),
        shell
    );
    assert_eq!(refused(70, ""), shell);
    assert!(refused(71, "").contains("/app"));
    let user = "Error response from daemon: unable to find user www-data: no matching entries";
    assert!(refused(1, user).starts_with("There is no user www-data"));
    assert_eq!(
        with("version", Outcome::NotFound),
        texts("docker.error.missing", "")
    );
}

#[test]
fn a_new_container_needs_its_network_but_not_its_image() {
    assert!(check_with(RUNS_NEW, engine).is_ok());
    let mut settings = RUNS_NEW.to_vec();
    settings.push((NETWORK, "nowhere"));
    let message = check_with(&settings, engine).unwrap_err();
    assert_eq!(message, texts("docker.error.network", "nowhere"));
}

#[test]
fn lists_load_and_a_failed_one_can_be_typed_over() {
    let (first, last) = form(target(RUNS_IN_APP), None);
    let Input::Select { state, .. } = input(&first, CONTAINER) else {
        panic!("a list")
    };
    assert_eq!(state, Options::Loading);
    let Input::Select { options, .. } = input(&last, CONTAINER) else {
        panic!("a list")
    };
    let names: Vec<_> = options.iter().map(ui::Choice::shown).collect();
    assert_eq!(names, ["app", "other"]);
    let Input::Select { options, .. } = input(&last, client::CONTEXT) else {
        panic!("a list")
    };
    let names: Vec<_> = options.iter().map(ui::Choice::shown).collect();
    assert_eq!(names, ["Current", "default", "build"]);
    assert_eq!(last.paths.len(), 1);
    assert_eq!(
        (&*last.paths[0].project, &*last.paths[0].target),
        (".", "/app")
    );

    let mut broken = target(RUNS_IN_APP);
    let gone = |id: &str| ProbeResult {
        id: id.into(),
        outcome: Outcome::NotFound,
    };
    broken.results = [CONTAINERS, INSPECT, "contexts"].map(gone).into();
    let (form, _) = form(broken, None);
    let Input::Select {
        state, editable, ..
    } = input(&form, CONTAINER)
    else {
        panic!("a list")
    };
    assert_eq!(state, Options::Failed(texts("docker.error.missing", "")));
    assert!(editable && form.paths.is_empty());
}

#[test]
fn another_container_or_way_brings_its_directory() {
    let set = |settings: &[(&str, &str)], changed: Option<&str>| {
        let (_, form) = form(target(settings), changed);
        form.view.expect("a view").set.remove(DIRECTORY)
    };
    let old = &[(CONTAINER, "app"), (DIRECTORY, "/old")][..];
    assert_eq!(set(old, Some(CONTAINER)).as_deref(), Some("/app"));
    assert_eq!(set(old, Some(USER)), None);
    assert_eq!(set(old, None), None);
    assert_eq!(set(&[(MODE, NEW)], Some(MODE)).as_deref(), Some("/app"));
    assert_eq!(set(&[(MODE, NEW), (DIRECTORY, "/srv")], Some(MODE)), None);

    // Without the project among its mounts, a container has its own directory.
    let mut elsewhere = target(&[(CONTAINER, "app")]);
    elsewhere.place.root = Some("/home/ada/other".into());
    let (_, form) = form(elsewhere, Some(CONTAINER));
    assert_eq!(form.paths, []);
    assert_eq!(form.view.expect("a view").set[DIRECTORY], "/srv");
}

#[test]
fn every_text_is_there_in_both_languages() {
    let source = include_str!("../../../../locales/docker.yml");
    let keys: Vec<&str> = source
        .lines()
        .filter_map(|line| {
            line.strip_suffix(':')
                .filter(|key| key.starts_with("docker.") || key.starts_with("compose."))
        })
        .collect();
    assert!(keys.len() > 40);
    let code = [
        include_str!("../container.rs"),
        include_str!("../client.rs"),
        include_str!("../common.rs"),
        include_str!("../compose.rs"),
    ]
    .concat();
    for key in keys {
        assert!(code.contains(&format!("\"{key}\"")), "{key} is not used");
        for locale in ["en", "pl"] {
            assert!(!t!(key, locale = locale).contains(key), "{key} in {locale}");
        }
    }
}

/// The place of a host that has the project somewhere else.
fn elsewhere(settings: &[(&str, &str)]) -> Target {
    let mut target = target(settings);
    target.settings.insert(client::THROUGH.into(), "b1".into());
    target.place = Place {
        root: Some("/srv/shop".into()),
        os: Some(Os::Linux),
        name: Some("build".into()),
        at: Some("on another computer".into()),
        ..Place::default()
    };
    target
}

#[test]
fn a_target_through_another_mounts_what_is_there_and_says_where_it_is() {
    let request = CommandRequest {
        target: elsewhere(RUNS_NEW),
        ..request(&[])
    };
    let launch = command(request).unwrap();
    let mount = "type=bind,source=/srv/shop,target=/app";
    assert!(launch.command.args.iter().any(|arg| arg == mount));

    let (_, there) = form(elsewhere(RUNS_IN_APP), None);
    assert_eq!(there.summary.title, "Container on another computer");
    let view = there.view.as_ref().unwrap();
    let mut fields = view.controls().filter_map(|control| control.field());
    assert!(fields.any(|field| field.description.contains("on build")));
    // The way to it is broken: it is still not this computer.
    let mut lost = elsewhere(RUNS_IN_APP);
    lost.place = Place::default();
    let (_, lost) = form(lost, None);
    assert_eq!(
        lost.summary.title,
        t!("docker.summary.elsewhere", locale = "en")
    );
}

#[test]
fn another_way_forgets_the_context_of_the_place_before() {
    let mut target = elsewhere(RUNS_IN_APP);
    let set = |target: &Target| {
        let (_, form) = form(target.clone(), Some(client::THROUGH));
        form.view.unwrap().set
    };
    assert!(!set(&target).contains_key(client::CONTEXT));
    target
        .settings
        .insert(client::CONTEXT.into(), "default".into());
    assert_eq!(set(&target)[client::CONTEXT], "");
}

#[test]
fn a_container_is_a_place_for_other_targets_too() {
    let place = |settings: &[(&str, &str)]| {
        Docker.place(&PlaceRequest {
            target: target(settings),
            paths: Vec::new(),
            asked: true,
        })
    };
    let PlaceReply::Known(found) = place(RUNS_IN_APP) else {
        panic!("a place")
    };
    assert_eq!(
        (found.root.as_deref(), found.os),
        (Some("/app"), Some(Os::Linux))
    );
    let refused = place(&[(DIRECTORY, "app")]);
    assert!(matches!(refused, PlaceReply::Failed { .. }), "{refused:?}");
}

#[test]
fn a_new_container_waits_for_a_run_or_a_check() {
    for (preview, asked, starts) in [
        (false, false, false),
        (true, false, true),
        (false, true, true),
    ] {
        let mut request = request(RUNS_NEW);
        (request.preview, request.asked) = (preview, asked);
        let mut target = target(RUNS_NEW);
        let reply = loop {
            request.target = target.clone();
            match Docker.command(&request) {
                CommandReply::Probes { probes } if !probes.iter().any(|probe| probe.effect) => {
                    target
                        .results
                        .extend(probes.into_iter().map(|probe| ProbeResult {
                            outcome: engine(&line(&probe.command)),
                            id: probe.id,
                        }));
                }
                reply => break reply,
            }
        };
        let launched = matches!(reply, CommandReply::Launch(_));
        assert_eq!(launched, starts, "{preview} {asked}: {reply:?}");
    }
}
