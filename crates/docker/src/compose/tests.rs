use super::*;
use neruvik_plugin_sdk::targets::{Directory, Os, Place, ProbeResult, Value};
use neruvik_plugin_sdk::ui::Input;

const CONTEXTS: &str = concat!(
    r#"{"Current":true,"DockerEndpoint":"unix:///var/run/docker.sock","Name":"default"}"#,
    "\n",
    r#"{"Current":false,"DockerEndpoint":"ssh://ada@build","Name":"build"}"#,
);
const VERSION_OUT: &str = r#"{"Server":{"Version":"29.1.0"}}"#;
const CONFIG_OUT: &str = r#"{"name":"shop","services":{"app":{"working_dir":"/app","volumes":[
    {"type":"bind","source":"/home/ada/shop","target":"/srv/app"},
    {"type":"volume","source":"vendor","target":"/srv/app/vendor"}]}}}"#;

fn exited(code: i32, stdout: &str, stderr: &str) -> Outcome {
    Outcome::Exited {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

fn line(command: &Command) -> String {
    format!("{} {}", command.program, command.args.join(" "))
}

fn lines(commands: &[Command]) -> Vec<String> {
    commands.iter().map(line).collect()
}

fn ps(id: &str, state: &str, oneoff: &str) -> String {
    format!(
        r#"{{"ID":"{id}","State":"{state}","Labels":"com.docker.compose.oneoff={oneoff},x=a,b"}}"#
    )
}

fn facts(number: &str) -> String {
    format!(
        r#"{{"id":"id{number}","name":"/shop-app-{number}","status":"running","directory":"/app","number":"{number}","mounts":[{{"Type":"bind","Source":"/home/ada/shop","Destination":"/app"}}]}}"#
    )
}

/// A project whose service `app` has a second and a third replica running; the first was
/// stopped.
fn engine(command: &str) -> Outcome {
    let word = |word: &str| command.split(' ').any(|other| other == word);
    if word("ls") && word("context") {
        return exited(0, CONTEXTS, "");
    }
    if command.ends_with("compose version") {
        return exited(0, "Docker Compose version v2", "");
    }
    if word("version") {
        return exited(0, VERSION_OUT, "");
    }
    if command.ends_with("compose run --help") {
        return exited(
            0,
            "      --no-recreate   If dependent containers already exist",
            "",
        );
    }
    if word("--services") {
        return exited(0, "app\ndb\n", "");
    }
    if word("--variables") {
        return exited(
            0,
            "NAME  REQUIRED  DEFAULT VALUE\nAPP_ENV  false  dev\n",
            "",
        );
    }
    if word("--format") && word("config") {
        return exited(0, CONFIG_OUT, "");
    }
    if word("ps") {
        let containers = [
            ps("one", "exited", "False"),
            ps("run", "running", "True"),
            ps("three", "running", "False"),
            ps("two", "running", "False"),
        ];
        return exited(0, &containers.join("\n"), "");
    }
    if word("inspect") {
        assert!(!word("run"), "a container of `run` is not the service");
        return exited(0, &format!("{}\n{}", facts("3"), facts("2")), "");
    }
    assert!(command.contains(" exec "), "{command}");
    exited(0, "", "")
}

/// The same project without a running container.
fn stopped(command: &str) -> Outcome {
    if command.contains(" up ") {
        return exited(0, "", "");
    }
    if command.split(' ').any(|word| word == "ps") {
        return exited(0, &ps("one", "exited", "False"), "");
    }
    engine(command)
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

const APP: &[(&str, &str)] = &[(SERVICE, "app"), (USER, "www-data"), (DIRECTORY, "/app")];
const NEW_APP: &[(&str, &str)] = &[(SERVICE, "app"), (MODE, NEW), (USER, "www-data")];

fn request(settings: &[(&str, &str)]) -> CommandRequest {
    CommandRequest {
        target: target(settings),
        run: "5f0c".into(),
        program: "php".into(),
        args: vec!["vendor/bin/phpunit".into(), "--testdox".into()],
        directory: Directory::Project(".".into()),
        variables: BTreeMap::from([("APP_KEY".into(), "secret value".into())]),
        paths: Vec::new(),
        preview: false,
        asked: true,
    }
}

/// Runs the probes as Neruvik does, and tells what ran.
fn settle<T>(
    target: &mut Target,
    engine: impl Fn(&str) -> Outcome,
    mut ask: impl FnMut(&Target) -> Result<T, Vec<Probe>>,
) -> (T, Vec<String>) {
    let mut ran = Vec::new();
    for _ in 0..=8 {
        let probes = match ask(target) {
            Ok(done) => return (done, ran),
            Err(probes) => probes,
        };
        assert_ne!(probes, []);
        // Those that change something come first, and what was read before them is old.
        if probes.iter().any(|probe| probe.effect) {
            target.results.retain(|result| result.id.starts_with(UP));
        }
        let (effects, reads): (Vec<_>, Vec<_>) = probes.into_iter().partition(|probe| probe.effect);
        for probe in effects.into_iter().chain(reads) {
            assert!(target.result(&probe.id).is_none(), "{} again", probe.id);
            let command = line(&probe.command);
            let root = target.place.root.as_deref();
            if command.contains(" compose ")
                && !command.ends_with(" version")
                && !command.ends_with(" --help")
            {
                assert_eq!(probe.command.directory.as_deref(), root, "{command}");
            }
            target.results.push(ProbeResult {
                outcome: engine(&command),
                id: probe.id,
            });
            ran.push(command);
        }
    }
    panic!("it keeps asking");
}

fn command_with(
    mut request: CommandRequest,
    engine: impl Fn(&str) -> Outcome,
) -> (Result<Launch, String>, Vec<String>) {
    let mut target = std::mem::take(&mut request.target);
    settle(&mut target, engine, |target| {
        request.target = target.clone();
        match Compose.command(&request) {
            CommandReply::Probes { probes } => Err(probes),
            CommandReply::Launch(launch) => Ok(Ok(launch)),
            CommandReply::Failed { message } => Ok(Err(message)),
        }
    })
}

type Checked = Result<String, (String, Option<Offer>)>;

fn check_with(target: Target, engine: impl Fn(&str) -> Outcome) -> (Checked, Vec<String>) {
    settle(&mut { target }, engine, |target| {
        let target = target.clone();
        match Compose.check(&CheckRequest {
            target,
            asked: false,
        }) {
            Check::Probes { probes } => Err(probes),
            Check::Ok { detail } => Ok(Ok(detail)),
            Check::Failed { message, offer } => Ok(Err((message, offer))),
        }
    })
}

fn form(
    target: Target,
    changed: Option<&str>,
    action: Option<&str>,
    engine: impl Fn(&str) -> Outcome,
) -> (Form, Vec<String>) {
    settle(&mut { target }, engine, |target| {
        let request = FormRequest {
            target: target.clone(),
            changed: changed.map(str::to_owned),
            action: action.map(str::to_owned),
        };
        let form = Compose.form(&request).expect("a form");
        assert!(form.is_valid());
        if form.probes.is_empty() {
            Ok(form)
        } else {
            Err(form.probes)
        }
    })
}

fn field<'f>(form: &'f Form, id: &str) -> &'f neruvik_plugin_sdk::ui::Field {
    let view = form.view.as_ref().expect("a view");
    let control = view.controls().find(|control| control.id == id);
    control
        .and_then(|control| control.field())
        .unwrap_or_else(|| panic!("no field {id}"))
}

fn says(key: &str, name: &str) -> String {
    t!(key, locale = "en", name = name).into_owned()
}

#[test]
fn a_program_goes_to_the_lowest_replica_and_stops_there() {
    let (launch, _) = command_with(request(APP), engine);
    let launch = launch.unwrap();
    assert_eq!(
        launch.command.args,
        [
            "compose",
            "exec",
            "-T",
            "--index",
            "2",
            "-u",
            "www-data",
            "-e",
            "NERUVIK_RUN_5f0c=1",
            "-e",
            "APP_KEY",
            "app",
            "php",
            "vendor/bin/phpunit",
            "--testdox",
        ]
    );
    assert_eq!(launch.command.directory.as_deref(), Some("/home/ada/shop"));
    assert_eq!(
        launch.command.variables["APP_KEY"],
        Value::Text("secret value".into())
    );
    // As the mockup: the directory of the image needs no option.
    assert_eq!(
        launch.display.join(" "),
        "docker compose exec -T -u www-data -e APP_KEY app php vendor/bin/phpunit --testdox"
    );
    for (command, none) in [(&launch.stop[0], "1"), (&launch.cleanup[0], "0")] {
        assert!(
            line(command).starts_with("docker exec -u www-data id2 sh -c "),
            "{command:?}"
        );
        assert!(line(command).ends_with(&format!("sh 5f0c {none}")));
    }
    assert_eq!(
        launch
            .exits
            .iter()
            .map(|exit| exit.code)
            .collect::<Vec<_>>(),
        [126, 127]
    );
}

#[test]
fn files_the_project_and_the_context_come_before_the_subcommand() {
    let settings = [
        APP,
        &[
            (FILES, " compose.yaml , ,deploy/compose dev.yaml"),
            (PROJECT, "shop_1"),
            (client::CONTEXT, "build"),
            (DIRECTORY, "/srv"),
        ],
    ]
    .concat();
    let (launch, ran) = command_with(request(&settings), engine);
    let launch = launch.unwrap();
    let start = [
        "--context",
        "build",
        "compose",
        "-f",
        "compose.yaml",
        "-f",
        "deploy/compose dev.yaml",
        "-p",
        "shop_1",
        "exec",
    ];
    assert_eq!(launch.command.args[..10], start);
    assert_eq!(launch.display[1..11], start);
    assert!(launch.command.args.windows(2).any(|w| w == ["-w", "/srv"]));
    assert!(
        ran.iter().any(|command| command.ends_with(
            "-f compose.yaml -f deploy/compose dev.yaml -p shop_1 --profile * config --services"
        )),
        "{ran:?}"
    );
}

#[test]
fn a_variable_that_compose_reads_does_not_reach_its_environment() {
    let mut own = request(APP);
    own.variables.insert("APP_ENV".into(), "test".into());
    let (launch, _) = command_with(own, engine);
    let launch = launch.unwrap();
    assert!(launch.command.args.contains(&"APP_ENV=test".to_owned()));
    assert!(!launch.command.variables.contains_key("APP_ENV"));
    assert!(launch.command.variables.contains_key("APP_KEY"));
    assert!(!launch.display.join(" ").contains("test $"));
    assert!(launch.display.join(" ").contains("-e APP_ENV -e APP_KEY"));
}

#[test]
fn a_new_container_has_the_name_of_the_run_and_is_ended_by_it() {
    let (launch, ran) = command_with(request(NEW_APP), engine);
    let launch = launch.unwrap();
    assert_eq!(
        launch.command.args,
        [
            "compose",
            "run",
            "--rm",
            "-T",
            "--no-recreate",
            "--name",
            "neruvik-5f0c",
            "-u",
            "www-data",
            "-e",
            "APP_KEY",
            "app",
            "php",
            "vendor/bin/phpunit",
            "--testdox",
        ]
    );
    assert_eq!(launch.display[..4], ["docker", "compose", "run", "--rm"]);
    assert!(!launch.display.contains(&"--name".to_owned()));
    assert_eq!(
        lines(&launch.stop),
        ["docker top neruvik-5f0c", "docker stop -t 3 neruvik-5f0c"]
    );
    assert_eq!(lines(&launch.cleanup)[1], "docker rm -f -v neruvik-5f0c");
    assert_eq!(launch.exits, []);
    assert!(!ran.iter().any(|command| command.contains(" ps ")));
}

#[test]
fn a_compose_that_cannot_keep_dependencies_is_not_asked_to() {
    let old = |command: &str| {
        if command.ends_with("run --help") {
            return exited(0, "      --no-deps   Don't start linked services", "");
        }
        engine(command)
    };
    let (launch, _) = command_with(request(NEW_APP), old);
    let args = launch.unwrap().command.args;
    assert_eq!(args[..4], ["compose", "run", "--rm", "-T"]);
    assert!(!args.contains(&"--no-recreate".to_owned()));
}

#[test]
fn a_directory_follows_the_pairs() {
    let mut sub = request(&[(SERVICE, "app")]);
    sub.directory = Directory::Project("web".into());
    let (message, _) = command_with(sub, engine);
    assert!(message.unwrap_err().contains("web"));

    let mut sub = request(&[(SERVICE, "app")]);
    sub.directory = Directory::Project("web".into());
    sub.paths = vec![PathPair {
        project: ".".into(),
        target: "/srv/app".into(),
        ..PathPair::default()
    }];
    let (launch, _) = command_with(sub, engine);
    let args = launch.unwrap().command.args;
    assert!(args.windows(2).any(|w| w == ["-w", "/srv/app/web"]));
}

#[test]
fn a_stopped_service_is_started_by_a_run_only() {
    let checked = check_with(target(APP), stopped);
    assert_eq!(checked.0, Ok(says("compose.ready.starts", "app")));
    assert!(!checked.1.iter().any(|command| command.contains(" up ")));

    // The command in the editor is shown without starting anything.
    let mut shown = request(APP);
    shown.preview = true;
    let (launch, ran) = command_with(shown, stopped);
    assert!(launch.is_ok() && !ran.iter().any(|command| command.contains(" up ")));

    let started = std::cell::Cell::new(false);
    let up = |command: &str| {
        if command.contains(" up ") {
            started.set(true);
            return exited(0, "", "");
        }
        if started.get() {
            engine(command)
        } else {
            stopped(command)
        }
    };
    let (launch, ran) = command_with(request(APP), up);
    let index = launch.unwrap().command.args.iter().any(|arg| arg == "2");
    assert!(index);
    assert!(
        ran.iter().any(|command| command
            .ends_with("compose up -d --no-recreate --quiet-pull --wait --wait-timeout 280 app")),
        "{ran:?}"
    );
}

#[test]
fn a_service_that_does_not_start_says_why_and_an_old_compose_does_not_wait() {
    let fails = |command: &str| {
        if command.contains(" up ") {
            let stderr = " Container shop-app-1 Starting\nno such image: shop\n";
            return exited(1, "", stderr);
        }
        stopped(command)
    };
    let (message, _) = command_with(request(APP), fails);
    assert_eq!(
        message.unwrap_err(),
        "The service app did not start: no such image: shop"
    );
    let old = |command: &str| {
        if command.contains(" --wait ") {
            return exited(16, "", "unknown flag: --wait");
        }
        if command.contains(" up ") {
            return exited(0, "", "");
        }
        stopped(command)
    };
    let (message, ran) = command_with(request(APP), old);
    // It says it started it and it is still not there.
    assert_eq!(message.unwrap_err(), says("compose.error.stopped", "app"));
    let plain = "compose up -d --no-recreate --quiet-pull app";
    assert!(
        ran.iter().any(|command| command.ends_with(plain)),
        "{ran:?}"
    );
}

#[test]
fn a_service_that_may_not_be_started_is_offered() {
    let settings = [APP, &[(START, "false")]].concat();
    let (checked, ran) = check_with(target(&settings), stopped);
    let (message, offer) = checked.unwrap_err();
    assert_eq!(message, says("compose.error.stopped", "app"));
    let offer = offer.expect("an offer");
    assert_eq!(
        (&*offer.action, &*offer.label),
        (START_ACTION, "Start the service")
    );
    assert!(!ran.iter().any(|command| command.contains(" up ")));
    let (launch, _) = command_with(request(&settings), stopped);
    assert_eq!(launch.unwrap_err(), says("compose.error.stopped", "app"));

    // The form of the action starts it, and only then.
    let (_, ran) = form(target(&settings), None, None, stopped);
    assert!(!ran.iter().any(|command| command.contains(" up ")));
    let (_, ran) = form(target(&settings), None, Some(START_ACTION), stopped);
    assert!(ran.iter().any(|command| command.contains(" up ")));
    let fails = |command: &str| {
        if command.contains(" up ") {
            return exited(1, "", "port is already allocated");
        }
        stopped(command)
    };
    let (shown, _) = form(target(&settings), None, Some(START_ACTION), fails);
    let error = &field(&shown, SERVICE).error;
    assert!(error.ends_with("port is already allocated"), "{error}");
}

#[test]
fn the_ways_a_project_cannot_be_used_are_told_apart() {
    let broken = |answer: (&'static str, Outcome)| {
        move |command: &str| {
            if command.ends_with(answer.0) {
                answer.1.clone()
            } else {
                engine(command)
            }
        }
    };
    let told = |settings: &[(&str, &str)], answer| {
        check_with(target(settings), broken(answer))
            .0
            .unwrap_err()
            .0
    };
    let none = exited(1, "", "no configuration file provided: not found\n");
    assert_eq!(
        told(APP, ("--services", none)),
        says("compose.error.no_files", "")
    );
    let invalid = "validating /x/compose.yaml: services.app additional properties 'nope'";
    let message = told(APP, ("--services", exited(1, "", invalid)));
    assert!(message.ends_with(invalid), "{message}");
    for text in [
        "docker: unknown command: docker compose\n\nRun 'docker --help' for more information",
        "docker: 'compose' is not a docker command.",
    ] {
        let message = told(APP, ("compose version", exited(1, "", text)));
        assert_eq!(message, says("compose.error.missing", ""));
    }
    let message = told(APP, ("compose version", Outcome::NotFound));
    assert_eq!(message, t!("docker.error.missing", locale = "en"));
    let down = exited(1, "", "failed to connect to the docker API at unix:///x");
    let message = told(APP, ("version --format {{json .}}", down));
    assert!(
        message.starts_with("The Docker engine is not running"),
        "{message}"
    );
    let unknown = [(SERVICE, "web")];
    let message = told(&unknown, ("nothing", Outcome::TimedOut));
    assert_eq!(message, says("compose.error.unknown", "web"));
    for (state, key) in [
        ("paused", "compose.error.paused"),
        ("restarting", "compose.error.restarting"),
    ] {
        let containers = exited(0, &ps("one", state, "False"), "");
        assert_eq!(
            told(APP, ("--format json app", containers)),
            says(key, "app")
        );
    }
}

#[test]
fn what_could_be_an_option_or_is_nowhere_is_refused_before_any_command() {
    for (field, value) in [
        (FILES, "compose.yaml,-"),
        (FILES, "--env-file=x"),
        (PROJECT, "-p"),
        (PROJECT, "Shop"),
        (SERVICE, "--privileged"),
        (USER, "-x"),
        (DIRECTORY, "app"),
        (client::CONTEXT, "--x"),
    ] {
        let mut request = request(APP);
        request.target.settings.insert(field.into(), value.into());
        let (launch, ran) = command_with(request, engine);
        assert!(
            launch.is_err() && ran.is_empty(),
            "{field} {value}: {ran:?}"
        );
    }
    let mut nowhere = request(APP);
    nowhere.target.place.root = None;
    let (launch, ran) = command_with(nowhere, engine);
    assert_eq!(launch.unwrap_err(), says("compose.error.no_root", ""));
    assert_eq!(ran, [""; 0]);
    // Absolute files need no directory of the project.
    let mut absolute = request(&[APP, &[(FILES, r"C:\shop\compose.yaml,/x.yaml")]].concat());
    absolute.target.place.root = None;
    assert!(command_with(absolute, engine).0.is_ok());
}

#[test]
fn the_form_lists_services_and_finds_paths_and_the_directory() {
    let mut unset = target(&[(SERVICE, "app")]);
    let (shown, _) = form(unset.clone(), Some(SERVICE), None, engine);
    let Input::Select { options, .. } = &field(&shown, SERVICE).input else {
        panic!("a list")
    };
    let names: Vec<_> = options.iter().map(|option| &*option.value).collect();
    assert_eq!(names, ["app", "db"]);
    let pairs: Vec<_> = shown
        .paths
        .iter()
        .map(|pair| (&*pair.project, &*pair.target, &*pair.origin))
        .collect();
    assert_eq!(pairs, [(".", "/app", "from a volume of the service")]);
    assert_eq!(shown.view.as_ref().unwrap().set[DIRECTORY], "/app");
    assert!(
        shown
            .view
            .as_ref()
            .unwrap()
            .controls()
            .any(|c| c.id == START)
    );

    // Without a running container the files tell.
    unset.settings.insert(MODE.into(), NEW.into());
    let (shown, ran) = form(unset.clone(), None, None, stopped);
    assert_eq!(shown.paths[0].target, "/srv/app");
    assert!(!ran.iter().any(|command| command.contains(" up ")));
    assert!(
        !shown
            .view
            .as_ref()
            .unwrap()
            .controls()
            .any(|c| c.id == START)
    );
    let serialized = serde_json::to_string(&shown.view).unwrap();
    assert!(serialized.contains(r#""hint":"shop""#), "{serialized}");

    // Windows paths of volumes are compared as Windows does.
    let windows = |command: &str| {
        if command.contains("--format json app") && command.contains("config") {
            let volumes = r#"{"services":{"app":{"volumes":[{"type":"bind","source":"C:\\Users\\ada\\shop","target":"/app"}]}}}"#;
            return exited(0, volumes, "");
        }
        stopped(command)
    };
    unset.place.os = Some(Os::Windows);
    unset.place.root = Some(r"C:\Users\Ada\Shop".into());
    let (shown, _) = form(unset.clone(), None, None, windows);
    assert_eq!(shown.paths[0].target, "/app");

    // Another computer's files are not these.
    unset
        .settings
        .insert(client::CONTEXT.into(), "build".into());
    let (shown, _) = form(unset, None, None, engine);
    assert_eq!(shown.paths, []);
}

#[test]
fn a_form_of_broken_files_keeps_the_name_and_says_why() {
    let broken = |command: &str| {
        if command.ends_with("--services") {
            return exited(1, "", "failed to parse compose.yaml: yaml: line 4: x");
        }
        engine(command)
    };
    let (shown, _) = form(target(APP), None, None, broken);
    let select = field(&shown, SERVICE);
    let text = serde_json::to_string(select).unwrap();
    assert!(
        text.contains("yaml: line 4: x") && text.contains("app"),
        "{text}"
    );
}

/// Every command that is asked for, until the plugin needs nothing more.
fn asked_for<T>(
    mut target: Target,
    engine: impl Fn(&str) -> Outcome,
    mut ask: impl FnMut(&Target) -> Result<T, Vec<Probe>>,
) -> (T, Vec<Command>) {
    let mut ran = Vec::new();
    loop {
        match ask(&target) {
            Ok(done) => return (done, ran),
            Err(probes) => {
                for probe in probes {
                    target.results.push(ProbeResult {
                        outcome: engine(&line(&probe.command)),
                        id: probe.id,
                    });
                    ran.push(probe.command);
                }
            }
        }
        assert!(ran.len() < 50, "it keeps asking");
    }
}

fn answer(reply: CommandReply) -> Result<Result<Launch, String>, Vec<Probe>> {
    match reply {
        CommandReply::Probes { probes } => Err(probes),
        CommandReply::Launch(launch) => Ok(Ok(launch)),
        CommandReply::Failed { message } => Ok(Err(message)),
    }
}

/// The commands of a form, a check, a preview and a command, all asked for by the person or not.
fn everything(asked: bool, settings: &[(&str, &str)]) -> Vec<Command> {
    let mut all = Vec::new();
    let action = asked.then(|| START_ACTION.to_owned());
    let engine = |command: &str| {
        if command.contains(" up ") {
            return exited(0, "", "");
        }
        engine(command)
    };
    let ((), ran) = asked_for(target(settings), engine, |target| {
        let form = Compose.form(&FormRequest {
            target: target.clone(),
            changed: None,
            action: action.clone(),
        });
        let form = form.expect("a form");
        if form.probes.is_empty() {
            Ok(())
        } else {
            Err(form.probes)
        }
    });
    all.extend(ran);
    let ((), ran) = asked_for(target(settings), engine, |target| {
        let target = target.clone();
        match Compose.check(&CheckRequest { target, asked }) {
            Check::Probes { probes } => Err(probes),
            Check::Ok { .. } => Ok(()),
            Check::Failed { message, .. } => panic!("{message}"),
        }
    });
    all.extend(ran);
    for preview in [true, false] {
        let mut request = CommandRequest {
            preview,
            asked,
            ..request(settings)
        };
        // One of the same name does not turn them on again.
        request
            .variables
            .insert(REMOTE_FILES[0].into(), "true".into());
        let (launch, ran) = asked_for(target(settings), engine, |target| {
            request.target = target.clone();
            answer(Compose.command(&request))
        });
        all.extend(ran);
        all.push(launch.expect("a command").command);
    }
    all
}

#[test]
fn only_what_the_person_asked_for_reads_remote_files() {
    let reads_files = |command: &Command| {
        let line = line(command);
        line.contains(" compose ") && !line.ends_with(" version") && !line.ends_with(" --help")
    };
    let refuses = |command: &Command| {
        REMOTE_FILES.map(|switch| command.variables.get(switch).cloned())
            == [(); 2].map(|()| Some(Value::Text("false".into())))
    };
    let looked = everything(false, APP);
    let commands: Vec<_> = looked
        .iter()
        .filter(|command| reads_files(command))
        .collect();
    for word in ["--services", "--format", "--variables", "ps", "exec"] {
        let has = |command: &&&Command| command.args.iter().any(|arg| arg == word);
        assert!(commands.iter().any(|command| has(&command)), "{word}");
    }
    for command in commands {
        assert!(refuses(command), "{command:?}");
    }
    for settings in [APP, NEW_APP] {
        for command in everything(true, settings) {
            let switched = REMOTE_FILES.map(|switch| command.variables.contains_key(switch));
            assert_eq!(switched, [false; 2], "{command:?}");
        }
    }
}

#[test]
fn remote_files_are_told_and_wait_for_a_check_or_a_run() {
    let refusing = |command: &str| {
        let reads = [" config ", " ps ", " exec "];
        if command.contains(" compose ") && reads.iter().any(|word| command.contains(word)) {
            let text = r#"git remote resource is disabled by "COMPOSE_EXPERIMENTAL_GIT_REMOTE""#;
            return exited(1, "", text);
        }
        engine(command)
    };
    let says = |key: &str| t!(key, locale = "en").into_owned();
    let remote = says("compose.error.remote");
    let (shown, _) = form(target(APP), None, None, refusing);
    let select = serde_json::to_string(field(&shown, SERVICE)).unwrap();
    assert!(
        select.contains(&remote) && select.contains("app"),
        "{select}"
    );
    let (checked, _) = check_with(target(APP), refusing);
    assert_eq!(checked, Err((remote, None)));
    // The command can still be shown, and is not run for it.
    let mut shown = request(APP);
    (shown.preview, shown.asked) = (true, false);
    let (launch, _) = command_with(shown, refusing);
    let display = launch.expect("a command").display.join(" ");
    assert!(display.starts_with("docker compose exec -T"), "{display}");
    // A person who turned them off reads why from Compose.
    let (launch, _) = command_with(request(APP), refusing);
    let message = launch.expect_err("a refusal");
    assert!(message.contains(REMOTE_FILES[0]), "{message}");
}

#[test]
fn a_new_container_waits_for_a_run_or_a_check() {
    let mut looked = request(NEW_APP);
    looked.asked = false;
    let (probes, _) = asked_for(target(NEW_APP), engine, |target| {
        looked.target = target.clone();
        match Compose.command(&looked) {
            CommandReply::Probes { probes } if probes.iter().any(|probe| probe.effect) => {
                Ok(probes)
            }
            reply => Err(answer(reply).expect_err("no command for nobody")),
        }
    });
    assert_eq!(probes.len(), 1);
}
