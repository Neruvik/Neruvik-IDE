//! Runs what the plugin answers with against a real engine, in containers of their own:
//!
//! `NERUVIK_TEST_DOCKER=1 cargo test -p neruvik-docker --test engine -- --ignored`
//!
//! Images that are missing are downloaded. One that is there is used as it is.

use neruvik_docker::client::CONTEXT;
use neruvik_docker::compose::{self, Compose, FILES, PROJECT, SERVICE, START};
use neruvik_docker::container::{
    CONTAINER, DIRECTORY, Docker, IMAGE, KIND, MODE, NETWORK, REMOVE, USER,
};
use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, Form, FormRequest,
    Launch, Os, Outcome, Place, Probe, ProbeResult, Provider, Target, Value,
};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::Path;
use std::process::{Child, Command as Local, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const ALPINE: &str = "alpine:latest";
const DEBIAN: &str = "debian:stable-slim";
/// The plugin whose targets have this kind.
fn plugin(kind: &str) -> Box<dyn Provider> {
    if kind == compose::KIND {
        Box::new(Compose)
    } else {
        Box::new(Docker)
    }
}

const NOTHING: &str = "nothing is started without NERUVIK_TEST_DOCKER=1";

/// Where commands run: this computer with a few other variables.
#[derive(Clone, Copy, Default)]
struct Here(&'static [(&'static str, &'static str)]);

impl Here {
    fn local(self, command: &Command) -> Local {
        let mut local = Local::new(&command.program);
        local.args(&command.args).stdin(Stdio::null());
        if let Some(directory) = &command.directory {
            local.current_dir(directory);
        }
        local.envs(self.0.iter().copied());
        for (name, value) in &command.variables {
            let Value::Text(text) = value else {
                panic!("a secret")
            };
            local.env(name, text);
        }
        local
    }

    /// Whether a command that ends a program does it before the deadline that Neruvik gives it.
    fn ends(self, command: &Command) -> bool {
        let mut child = self.local(command);
        let child = child.stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = child.spawn().expect("the docker command");
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().expect("a status") {
                return status.success();
            }
            if Instant::now() > end {
                let _ = child.kill();
                child.wait().expect("it ended");
                return false;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn outcome(self, command: &Command) -> Outcome {
        match self.local(command).output() {
            Ok(output) => Outcome::Exited {
                code: output.status.code(),
                stdout: text(&output.stdout),
                stderr: text(&output.stderr),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => Outcome::NotFound,
            Err(error) => panic!("{error}"),
        }
    }

    /// Answers the probes until there is an answer.
    fn settle<T>(
        self,
        target: &mut Target,
        mut ask: impl FnMut(&Target) -> Result<T, Vec<Probe>>,
    ) -> T {
        for _ in 0..=8 {
            let probes = match ask(target) {
                Ok(done) => return done,
                Err(probes) => probes,
            };
            // As Neruvik: what changes something runs first, and what was read before is old.
            if probes.iter().any(|probe| probe.effect) {
                target.results.retain(|result| result.id.starts_with("up"));
            }
            let (effects, reads): (Vec<_>, Vec<_>) =
                probes.into_iter().partition(|probe| probe.effect);
            for probe in effects.into_iter().chain(reads) {
                let outcome = self.outcome(&probe.command);
                target.results.push(ProbeResult {
                    id: probe.id,
                    outcome,
                });
            }
        }
        panic!("it keeps asking");
    }

    fn check(self, target: &Target) -> Result<String, String> {
        self.settle(&mut target.clone(), |target| {
            let target = target.clone();
            match plugin(&target.kind).check(&CheckRequest {
                target,
                asked: false,
            }) {
                Check::Probes { probes } => Err(probes),
                Check::Ok { detail } => Ok(Ok(detail)),
                Check::Failed { message, .. } => Ok(Err(message)),
            }
        })
    }

    fn launch(self, mut request: CommandRequest) -> Result<Launch, String> {
        let mut target = request.target.clone();
        self.settle(&mut target, |target| {
            request.target = target.clone();
            match plugin(&request.target.kind).command(&request) {
                CommandReply::Probes { probes } => Err(probes),
                CommandReply::Launch(launch) => Ok(Ok(launch)),
                CommandReply::Failed { message } => Ok(Err(message)),
            }
        })
    }
}

const HERE: Here = Here(&[]);

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn docker(args: &[&str]) -> Output {
    let output = Local::new("docker").args(args).output();
    output.expect("the docker command")
}

fn must(args: &[&str]) -> String {
    let output = docker(args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        text(&output.stderr)
    );
    text(&output.stdout).trim().to_owned()
}

/// Downloads an image unless it is there.
fn need(image: &str) {
    static PULLS: Mutex<()> = Mutex::new(());
    assert!(
        std::env::var_os("NERUVIK_TEST_DOCKER").is_some(),
        "{NOTHING}"
    );
    let _one = PULLS.lock().expect("no test failed here");
    if !docker(&["image", "inspect", image]).status.success() {
        must(&["pull", "-q", image]);
    }
}

fn unique() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("neruvik-qa-{}-{next}", std::process::id())
}

/// A container that does nothing, removed at the end.
struct Container(String);

impl Container {
    fn new(image: &str, options: &[&str]) -> Self {
        need(image);
        let container = Self(unique());
        let name = ["run", "-d", "--pull=never", "--name", &container.0];
        must(&[&name[..], options, &[image, "sleep", "600"]].concat());
        container
    }

    fn sh(&self, script: &str) -> String {
        must(&["exec", &self.0, "sh", "-c", script])
    }

    /// How many processes sleep for this many seconds. A dead one that nobody waited for is none.
    fn sleeping(&self, seconds: &str) -> usize {
        let script = "for dir in /proc/[0-9]*; do \
             { read -r stat <$dir/stat; } 2>/dev/null || continue; \
             case ${stat##*) } in Z*) continue;; esac; \
             tr '\\0' ' ' <$dir/cmdline 2>/dev/null; echo; done";
        let line = format!("sleep {seconds}");
        let lines = self.sh(script);
        lines.lines().filter(|other| other.trim() == line).count()
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        docker(&["rm", "-f", "-v", &self.0]);
    }
}

fn target(settings: &[(&str, &str)], root: Option<&Path>) -> Target {
    Target {
        kind: KIND.into(),
        settings: settings
            .iter()
            .map(|(field, value)| ((*field).to_owned(), (*value).to_owned()))
            .collect(),
        place: Place {
            root: root.map(|root| root.to_string_lossy().into_owned()),
            os: Some(Os::Linux),
            ..Place::default()
        },
        locale: "en".into(),
        ..Target::default()
    }
}

fn request(target: &Target, program: &[&str]) -> CommandRequest {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    CommandRequest {
        target: target.clone(),
        run: format!(
            "{:x}t{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
        program: program[0].into(),
        args: program[1..].iter().map(|arg| (*arg).to_owned()).collect(),
        directory: Directory::Project(".".into()),
        variables: BTreeMap::new(),
        paths: Vec::new(),
        preview: false,
        asked: true,
    }
}

fn until(what: &str, mut reached: impl FnMut() -> bool) {
    // Longer than a loaded engine takes; a wait ends as soon as it is reached.
    let end = Instant::now() + Duration::from_secs(60);
    while !reached() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// A run, and its end in the order of Neruvik.
struct Run {
    client: Child,
    launch: Launch,
}

impl Run {
    fn start(request: CommandRequest) -> Self {
        let launch = HERE.launch(request).expect("a command");
        let mut client = HERE.local(&launch.command);
        let client = client.stdout(Stdio::null()).stderr(Stdio::null());
        // Compose is a program of its own, which Neruvik ends with `docker`.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(client, 0);
        Self {
            client: client.spawn().expect("the client"),
            launch,
        }
    }

    /// False when the program may still be running.
    fn stop(self) -> bool {
        self.stop_and_then(|| ())
    }

    /// The same, with something that happens after the cleanup has removed for the first time.
    fn stop_and_then(mut self, late: impl FnOnce()) -> bool {
        // Every command runs, also after one that failed.
        let all = |commands: &[Command]| {
            let ended = |command: &&Command| HERE.ends(command);
            commands.iter().filter(ended).count() == commands.len()
        };
        let stopped = all(&self.launch.stop);
        #[cfg(unix)]
        let _ = Local::new("kill")
            .args(["-9", "--", &format!("-{}", self.client.id())])
            .stderr(Stdio::null())
            .status();
        let _ = self.client.kill();
        self.client.wait().expect("the client ended");
        if stopped || self.launch.cleanup.is_empty() {
            return stopped;
        }
        let mut commands = self.launch.cleanup.iter();
        let first = commands.position(|command| command.args.iter().any(|arg| arg == "rm"));
        let (first, rest) = self.launch.cleanup.split_at(first.map_or(0, |at| at + 1));
        let first = all(first);
        late();
        all(rest) && first
    }
}

const ODD: &str = " two  words 'one' \"two\" $HOME `id` \\ é日本 🦀\nnext line * ";

#[test]
#[ignore = "needs a Docker engine"]
fn arguments_and_variables_arrive_as_they_are() {
    for image in [ALPINE, DEBIAN] {
        let container = Container::new(image, &[]);
        let settings = [
            (CONTAINER, &*container.0),
            (USER, "nobody"),
            (DIRECTORY, "/tmp"),
        ];
        let script = "printf '%s|' \"$PWD\" \"$(id -un)\" \"$ODD\" \"$DOCKER_HOST\" \"$HOME\" \
             \"${EMPTY-unset}\" \"$@\"";
        let program = ["sh", "-c", script, "sh", ODD, "", "-x", "--", "$1"];
        let mut request = request(&target(&settings, None), &program);
        for (name, value) in [
            ("ODD", ODD),
            ("DOCKER_HOST", "tcp://nowhere:1"),
            ("HOME", "/nonexistent home"),
            ("EMPTY", ""),
        ] {
            request.variables.insert(name.into(), value.into());
        }
        let launch = HERE.launch(request).expect("a command");
        let output = HERE.outcome(&launch.command);
        let expected =
            format!("/tmp|nobody|{ODD}|tcp://nowhere:1|/nonexistent home||{ODD}||-x|--|$1|");
        assert_eq!(
            output.output(),
            Some(expected.as_str()),
            "{image}: {output:?}"
        );
        assert!(!launch.command.args.concat().contains("ODD="));
    }
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_stop_ends_one_run_with_all_it_started_and_leaves_nothing() {
    let images = [ALPINE, DEBIAN];
    thread::scope(|scope| {
        for image in images {
            scope.spawn(move || {
                let container = Container::new(image, &[]);
                let target = target(&[(CONTAINER, &container.0), (DIRECTORY, "/tmp")], None);
                // A session of its own, a child without its parent, one without the mark, and one
                // of another user, whose variables the script cannot read.
                let script = |time: &str| {
                    format!(
                        "setsid sh -c 'sleep {time} & wait' & (sleep {time} &); \
                         env -i sleep {time} & \
                         su -s /bin/sh nobody -c 'sleep {time} & wait' & exec sleep {time}"
                    )
                };
                let one = Run::start(request(&target, &["sh", "-c", &script("4001")]));
                let two = Run::start(request(&target, &["sh", "-c", &script("4002")]));
                until("both start", || {
                    container.sleeping("4001") == 5 && container.sleeping("4002") == 5
                });
                assert!(one.stop());
                assert_eq!(container.sleeping("4001"), 0, "{image}");
                assert_eq!(
                    container.sleeping("4002"),
                    5,
                    "{image}: the other run goes on"
                );
                assert!(two.stop());
                assert_eq!(container.sleeping("4002"), 0, "{image}");

                let stubborn = "trap '' TERM; sleep 4003 & while :; do wait; done";
                let run = Run::start(request(&target, &["sh", "-c", stubborn]));
                until("it starts", || container.sleeping("4003") == 1);
                assert!(run.stop());
                assert_eq!(container.sleeping("4003"), 0);
                let changed = must(&["diff", &container.0]);
                assert_eq!(changed, "", "{image}: files were left behind");
            });
        }
    });
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_stop_while_the_program_starts_leaves_nothing() {
    let container = Container::new(ALPINE, &[]);
    let project = tempfile::tempdir().expect("a project");
    let old = target(&[(CONTAINER, &container.0), (DIRECTORY, "/tmp")], None);
    let new = [(MODE, "new"), (IMAGE, ALPINE), (DIRECTORY, "/app")];
    let new = target(&new, Some(project.path()));
    let names = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for (index, delay) in [0, 10, 20, 30, 40, 60, 80, 120, 200, 300]
            .into_iter()
            .enumerate()
        {
            let (old, new, names) = (&old, &new, &names);
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(150 * index as u64));
                for target in [old, new] {
                    let request = request(target, &["sleep", "4004"]);
                    let name = format!("neruvik-{}", request.run);
                    names.lock().expect("a list").push(name);
                    let run = Run::start(request);
                    thread::sleep(Duration::from_millis(delay));
                    assert!(run.stop(), "after {delay} ms");
                }
            });
        }
    });
    // Later than any cleanup, which waits for what a busy engine still makes.
    thread::sleep(Duration::from_secs(10));
    assert_eq!(container.sleeping("4004"), 0);
    let all = must(&["ps", "-a", "--format", "{{.Names}} {{.Status}}"]);
    for name in names.into_inner().expect("a list") {
        assert!(!all.contains(&name), "{name} is left: {all}");
    }
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_container_that_is_made_but_not_started_or_made_late_is_removed() {
    need(ALPINE);
    let project = tempfile::tempdir().expect("a project");
    let settings = [(MODE, "new"), (IMAGE, ALPINE), (DIRECTORY, "/app")];
    let target = target(&settings, Some(project.path()));
    // What the engine does for a client that is gone: before the stop, and after the cleanup has
    // already looked once.
    thread::scope(|scope| {
        for late in [false, true] {
            let target = &target;
            scope.spawn(move || {
                let launch = HERE.launch(request(target, &["true"])).expect("a command");
                let name = launch.command.args.iter();
                let name = name.skip_while(|arg| *arg != "--name").nth(1);
                let made = Container(name.expect("a name").clone());
                let create = || {
                    must(&["create", "--pull=never", "--name", &made.0, ALPINE]);
                };
                let waiting = Command::new("docker").args(["events"]);
                let client = HERE.local(&waiting).stdout(Stdio::null()).spawn();
                let run = Run {
                    client: client.expect("a client"),
                    launch,
                };
                let ended = if late {
                    run.stop_and_then(create)
                } else {
                    create();
                    run.stop()
                };
                assert!(ended, "late: {late}");
                let left = docker(&["inspect", &made.0]).status.success();
                assert!(!left, "late: {late}: it is left");
            });
        }
    });
}

/// A network that is removed at the end.
struct Network(String);

impl Drop for Network {
    fn drop(&mut self) {
        docker(&["network", "rm", &self.0]);
    }
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_new_container_has_the_project_the_user_and_the_network() {
    need(ALPINE);
    let parent = tempfile::tempdir().expect("a directory");
    let project = parent.path().join("a, \"b\" é");
    std::fs::create_dir_all(project.join("sub")).expect("a project");
    std::fs::write(project.join("sub/file"), "from the project").expect("a file");
    let network = Network(unique());
    must(&["network", "create", &network.0]);
    let settings = [
        (MODE, "new"),
        (IMAGE, ALPINE),
        (DIRECTORY, "/work dir"),
        (USER, "65534:65534"),
        (NETWORK, &*network.0),
    ];
    let target = target(&settings, Some(&project));
    assert!(HERE.check(&target).is_ok());
    let script = "printf '%s|' \"$PWD\" \"$(cat file)\" \"$(id -u)\" \"$MARK\"; \
         cat /proc/1/comm; exit 7";
    let mut own = request(&target, &["sh", "-c", script]);
    own.directory = Directory::Project("sub".into());
    own.variables.insert("MARK".into(), ODD.into());
    let name = format!("neruvik-{}", own.run);
    let launch = HERE.launch(own).expect("a command");
    let Outcome::Exited { code, stdout, .. } = HERE.outcome(&launch.command) else {
        panic!("it ran")
    };
    let expected = format!("/work dir/sub|from the project|65534|{ODD}|docker-init\n");
    assert_eq!((code, stdout), (Some(7), expected));
    until("it is removed", || {
        !docker(&["inspect", &name]).status.success()
    });

    let long = request(&target, &["sleep", "600"]);
    let name = format!("neruvik-{}", long.run);
    let run = Run::start(long);
    let networks = "{{range $name, $_ := .NetworkSettings.Networks}}{{$name}}{{end}}";
    until("it runs", || {
        text(&docker(&["inspect", "-f", networks, &name]).stdout).trim() == network.0
    });
    assert!(run.stop());
    until("it is removed", || {
        !docker(&["inspect", &name]).status.success()
    });
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_project_that_is_not_there_is_no_empty_directory() {
    need(ALPINE);
    let parent = tempfile::tempdir().expect("a directory");
    let absent = parent.path().join("absent");
    let settings = [(MODE, "new"), (IMAGE, ALPINE), (DIRECTORY, "/app")];
    let launch = HERE.launch(request(&target(&settings, Some(&absent)), &["true"]));
    let launch = launch.expect("a command");
    let Outcome::Exited { code, stderr, .. } = HERE.outcome(&launch.command) else {
        panic!("docker answers")
    };
    assert_eq!(code, Some(125), "{stderr}");
    assert!(launch.exits.iter().any(|exit| exit.code == 125));
    assert!(!absent.exists());
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_container_that_is_kept_is_stopped_and_stays() {
    need(ALPINE);
    let project = tempfile::tempdir().expect("a project");
    let settings = [
        (MODE, "new"),
        (IMAGE, ALPINE),
        (DIRECTORY, "/app"),
        (REMOVE, "false"),
    ];
    let long = request(&target(&settings, Some(project.path())), &["sleep", "600"]);
    let kept = Container(format!("neruvik-{}", long.run));
    let run = Run::start(long);
    let status = || {
        let output = docker(&["inspect", "-f", "{{.State.Status}}", &kept.0]);
        text(&output.stdout).trim().to_owned()
    };
    until("it runs", || status() == "running");
    assert!(run.stop());
    assert_eq!(status(), "exited");
}

#[test]
#[ignore = "needs a Docker engine"]
fn a_container_that_cannot_be_used_says_why() {
    let container = Container::new(ALPINE, &[]);
    let with = |more: &[(&str, &str)]| {
        let settings = [&[(CONTAINER, &*container.0)], more].concat();
        HERE.check(&target(&settings, None))
    };
    assert!(
        with(&[(USER, "nobody"), (DIRECTORY, "/tmp")])
            .unwrap()
            .starts_with("Docker ")
    );
    let user = with(&[(USER, "stranger")]).unwrap_err();
    assert!(user.starts_with("There is no user stranger"), "{user}");
    let group = with(&[(USER, "nobody:strangers")]).unwrap_err();
    assert!(group.starts_with("There is no user"), "{group}");
    let directory = with(&[(DIRECTORY, "/no such")]).unwrap_err();
    assert!(
        directory.starts_with("There is no directory /no such"),
        "{directory}"
    );
    let context = with(&[(CONTEXT, "neruvik-qa-none")]).unwrap_err();
    assert!(
        context.starts_with("There is no Docker context"),
        "{context}"
    );

    must(&["pause", &container.0]);
    assert!(with(&[]).unwrap_err().ends_with("is paused."));
    must(&["unpause", &container.0]);
    // As an image without a shell.
    container.sh("rm /bin/sh");
    assert!(with(&[]).unwrap_err().contains("has no sh"));
    must(&["stop", "-t", "0", &container.0]);
    assert!(with(&[]).unwrap_err().ends_with("is stopped."));
    let refused = HERE.launch(request(
        &target(&[(CONTAINER, &container.0)], None),
        &["true"],
    ));
    assert!(refused.unwrap_err().ends_with("is stopped."));
    must(&["rm", "-f", &container.0]);
    assert!(with(&[]).unwrap_err().starts_with("There is no container"));
}

#[test]
#[ignore = "needs a Docker engine"]
fn an_engine_or_a_command_that_is_missing_is_told_apart() {
    need(ALPINE);
    let target = target(&[(CONTAINER, "neruvik-qa-none")], None);
    let unreachable = Here(&[("DOCKER_HOST", "unix:///nonexistent")]);
    let message = unreachable.check(&target).unwrap_err();
    assert!(
        message.starts_with("The Docker engine is not running"),
        "{message}"
    );
    // Rust looks for a program on the PATH that its child gets.
    let missing = Here(&[("PATH", "/nonexistent")]);
    let message = missing.check(&target).unwrap_err();
    assert_eq!(message, "The docker command was not found.");
}

#[test]
#[ignore = "needs a Docker engine"]
fn exit_codes_pass_and_those_of_docker_are_known() {
    let container = Container::new(ALPINE, &[]);
    let target = target(&[(CONTAINER, &container.0)], None);
    for (program, expected) in [
        (&["sh", "-c", "exit 42"][..], 42),
        (&["neruvik-no-such-program"], 127),
        (&["/etc"], 126),
    ] {
        let launch = HERE.launch(request(&target, program)).expect("a command");
        let Outcome::Exited { code, .. } = HERE.outcome(&launch.command) else {
            panic!("docker answers")
        };
        assert_eq!(code, Some(expected), "{program:?}");
        let explained = launch.exits.iter().any(|exit| exit.code == expected);
        assert_eq!(explained, expected != 42);
    }
}

#[test]
#[ignore = "needs a Docker engine"]
fn the_form_finds_the_container_and_its_mount() {
    let project = tempfile::tempdir().expect("a project");
    let root = project.path().to_string_lossy().into_owned();
    let mount = format!("type=bind,source={root},target=/srv/app");
    let container = Container::new(ALPINE, &["--mount", &mount]);
    let mut target = target(&[(CONTAINER, &container.0)], Some(project.path()));
    let form = HERE.settle(&mut target, |target| {
        let request = FormRequest {
            target: target.clone(),
            changed: Some(CONTAINER.into()),
            action: None,
        };
        let form: Form = Docker.form(&request).expect("a form");
        assert!(form.is_valid());
        if form.probes.is_empty() {
            Ok(form)
        } else {
            Err(form.probes)
        }
    });
    let pairs: Vec<_> = form
        .paths
        .iter()
        .map(|pair| (pair.project.as_str(), pair.target.as_str()))
        .collect();
    assert_eq!(pairs, [(".", "/srv/app")]);
    let view = form.view.expect("a view");
    assert_eq!(view.set[DIRECTORY], "/srv/app");
    assert!(serde_json::to_string(&view).unwrap().contains(&container.0));
}

/// A Compose project of its own, removed at the end with its containers, network and volumes.
struct Project {
    name: String,
    root: tempfile::TempDir,
}

impl Project {
    /// The service `app`, which depends on `db`, and `tools`, which has a profile.
    fn new() -> Self {
        need(ALPINE);
        let project = Self {
            name: unique(),
            root: tempfile::tempdir().expect("a project"),
        };
        let files = format!(
            "name: {}\n\
             services:\n\
             \x20 app:\n\
             \x20   image: {ALPINE}\n\
             \x20   command: sleep 600\n\
             \x20   init: true\n\
             \x20   working_dir: /app\n\
             \x20   volumes: [\".:/app\"]\n\
             \x20   environment: [\"MODE=${{APP_ENV:-dev}}\"]\n\
             \x20   depends_on: [db]\n\
             \x20 db:\n\
             \x20   image: {ALPINE}\n\
             \x20   command: sleep 600\n\
             \x20   init: true\n\
             \x20 tools:\n\
             \x20   image: {ALPINE}\n\
             \x20   profiles: [tools]\n",
            project.name
        );
        project.write("compose.yaml", &files);
        project
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.root.path().join(path), text).expect("a file");
    }

    fn compose(&self, args: &[&str]) -> Output {
        let output = Local::new("docker")
            .args(["compose", "-p", &self.name])
            .args(args)
            .current_dir(self.root.path())
            .stdin(Stdio::null())
            .output();
        output.expect("the docker command")
    }

    fn up(&self, args: &[&str]) {
        let output = self.compose(&[&["up", "-d", "--wait"], args].concat());
        assert!(output.status.success(), "{}", text(&output.stderr));
    }

    fn target(&self, more: &[(&str, &str)]) -> Target {
        let settings = [&[(SERVICE, "app")], more].concat();
        let mut target = target(&settings, Some(self.root.path()));
        target.kind = compose::KIND.into();
        target
    }

    /// How many containers there are of the project, those of `run` too.
    fn containers(&self) -> usize {
        let filter = format!("label=com.docker.compose.project={}", self.name);
        must(&["ps", "-a", "-q", "--filter", &filter])
            .lines()
            .count()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        self.compose(&["down", "-v", "--remove-orphans", "-t", "0"]);
    }
}

/// A replica of a service, which the project removes.
fn replica(project: &Project, number: u32) -> std::mem::ManuallyDrop<Container> {
    let name = format!("{}-app-{number}", project.name);
    std::mem::ManuallyDrop::new(Container(name))
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_runs_and_stops_in_the_lowest_running_replica() {
    let project = Project::new();
    project.up(&["--scale", "app=2", "app"]);
    let (first, second) = (replica(&project, 1), replica(&project, 2));
    let target = project.target(&[(PROJECT, &project.name)]);
    for container in [&first, &second] {
        let run = Run::start(request(&target, &["sleep", "4006"]));
        until("it starts", || container.sleeping("4006") == 1);
        assert!(run.stop());
        assert_eq!(container.sleeping("4006"), 0);
        // Then the next one is the lowest.
        must(&["stop", "-t", "0", &container.0]);
    }

    must(&["start", &second.0]);
    let script = "printf '%s|' \"$PWD\" \"$ODD\" \"$APP_ENV\" \"$MODE\"";
    let mut own = request(&target, &["sh", "-c", script]);
    own.variables.insert("ODD".into(), ODD.into());
    own.variables.insert("APP_ENV".into(), "test".into());
    let launch = HERE.launch(own).expect("a command");
    // The files read APP_ENV, so it is not given to the client.
    assert!(launch.command.args.contains(&"APP_ENV=test".to_owned()));
    let output = HERE.outcome(&launch.command);
    let expected = format!("/app|{ODD}|test|dev|");
    assert_eq!(output.output(), Some(expected.as_str()), "{output:?}");
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_starts_a_stopped_service_for_a_run_only() {
    let project = Project::new();
    let target = project.target(&[]);
    let detail = HERE.check(&target).expect("it can start");
    assert!(detail.contains("a run starts it"), "{detail}");
    assert_eq!(project.containers(), 0, "a check starts nothing");

    let kept = project.target(&[(START, "false")]);
    let message = HERE.check(&kept).unwrap_err();
    assert_eq!(message, "The service app is not running.");
    assert_eq!(project.containers(), 0);

    let launch = HERE.launch(request(&target, &["hostname"]));
    let launch = launch.expect("a command");
    assert!(HERE.outcome(&launch.command).output().is_some());
    assert_eq!(project.containers(), 2, "the service and what it needs");
    assert!(HERE.check(&kept).is_ok());
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_runs_a_new_container_and_leaves_none_of_it() {
    let project = Project::new();
    std::fs::create_dir(project.root.path().join("deploy")).expect("a directory");
    std::fs::rename(
        project.root.path().join("compose.yaml"),
        project.root.path().join("deploy/dev.yaml"),
    )
    .expect("the file moves");
    let settings = [
        (MODE, "new"),
        (SERVICE, "app"),
        (FILES, "deploy/dev.yaml"),
        (USER, "nobody"),
    ];
    let target = project.target(&settings[..]);
    let launch = HERE.launch(request(&target, &["sh", "-c", "id -un; exit 7"]));
    let launch = launch.expect("a command");
    let Outcome::Exited { code, stdout, .. } = HERE.outcome(&launch.command) else {
        panic!("it ran")
    };
    assert_eq!((code, stdout.as_str()), (Some(7), "nobody\n"));
    until("it is removed", || project.containers() == 1);

    let long = request(&target, &["sleep", "600"]);
    let name = format!("neruvik-{}", long.run);
    let run = Run::start(long);
    until("it runs", || {
        text(&docker(&["inspect", "-f", "{{.State.Status}}", &name]).stdout).trim() == "running"
    });
    assert!(run.stop());
    until("it is removed", || project.containers() == 1);
    // Stopped while Compose still starts the dependency.
    let run = Run::start(request(&target, &["sleep", "600"]));
    assert!(run.stop());
    thread::sleep(Duration::from_secs(5));
    assert_eq!(project.containers(), 1, "only the dependency stays");
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_says_what_is_wrong_with_a_project() {
    let project = Project::new();
    let check = |more: &[(&str, &str)]| {
        let mut target = project.target(&[]);
        for (field, value) in more {
            target.settings.insert((*field).into(), (*value).to_owned());
        }
        HERE.check(&target)
    };
    // A service with a profile is one too.
    assert!(check(&[(SERVICE, "tools")]).is_ok());
    let unknown = check(&[(SERVICE, "web")]).unwrap_err();
    assert_eq!(unknown, "There is no service web in the Compose files.");
    let absent = check(&[(FILES, "no.yaml")]).unwrap_err();
    assert!(absent.contains("no.yaml"), "{absent}");
    project.write("compose.yaml", "services:\n  app:\n    nope: 1\n");
    let invalid = check(&[]).unwrap_err();
    assert!(
        invalid.starts_with("Compose cannot read the files:") && invalid.contains("nope"),
        "{invalid}"
    );
    std::fs::remove_file(project.root.path().join("compose.yaml")).expect("removed");
    let missing = check(&[]).unwrap_err();
    assert!(missing.starts_with("There is no Compose file"), "{missing}");
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_stops_a_program_while_its_files_are_broken() {
    let project = Project::new();
    project.up(&["app"]);
    let app = replica(&project, 1);
    let run = Run::start(request(&project.target(&[]), &["sleep", "4007"]));
    until("it starts", || app.sleeping("4007") == 1);
    project.write("compose.yaml", "services:\n  app: [\n");
    assert!(run.stop());
    assert_eq!(app.sleeping("4007"), 0);
    // For the project to be removed.
    std::fs::remove_file(project.root.path().join("compose.yaml")).expect("removed");
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_leaves_a_dependency_that_exists_in_a_new_run() {
    let project = Project::new();
    let files = |command: &str| {
        format!(
            "name: {}\nservices:\n  app:\n    image: {ALPINE}\n    command: sleep 600\n    \
             depends_on: [db]\n  db:\n    image: {ALPINE}\n    command: {command}\n    \
             init: true\n    environment: [NERUVIK_QA_VALUE]\n",
            project.name
        )
    };
    project.write("compose.yaml", &files("sleep 600"));
    project.up(&["app"]);
    let database = || {
        must(&[
            "inspect",
            "-f",
            "{{.Id}}",
            &format!("{}-db-1", project.name),
        ])
    };
    let before = database();
    // The file changed, and a variable of the run is one that the dependency takes.
    project.write("compose.yaml", &files("sleep 601"));
    let target = project.target(&[(MODE, "new")]);
    let mut own = request(&target, &["true"]);
    own.variables
        .insert("NERUVIK_QA_VALUE".into(), "changed".into());
    let launch = HERE.launch(own).expect("a command");
    let output = HERE.outcome(&launch.command);
    assert!(output.output().is_some(), "{output:?}");
    assert_eq!(database(), before);
}

/// Counts what connects to it, and refuses it.
struct Listener {
    port: u16,
    asked: std::sync::Arc<Mutex<Vec<String>>>,
}

impl Listener {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
        let kept = std::sync::Arc::clone(&asked);
        // It goes on until the tests end.
        thread::spawn(move || {
            for mut stream in listener.incoming().map_while(Result::ok) {
                let mut first = [0; 400];
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let count = stream.read(&mut first).unwrap_or(0);
                kept.lock().expect("a list").push(text(&first[..count]));
                let answer =
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Self { port, asked }
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().expect("a list"))
    }
}

#[test]
#[ignore = "needs a Docker engine"]
fn compose_contacts_nobody_until_the_person_asks() {
    const VARIABLE: Here = Here(&[("NERUVIK_QA_MADE_UP", "made-up-value")]);
    need(ALPINE);
    let listener = Listener::new();
    let address = format!("127.0.0.1:{}/${{NERUVIK_QA_MADE_UP}}", listener.port);
    let service = "services:\n  app:\n    image: alpine\n";
    let files = [
        format!("include:\n  - path: http://{address}/x.git\n{service}"),
        format!("include:\n  - oci://{address}/x:1\n{service}"),
        format!(
            "services:\n  app:\n    extends: {{file: 'http://{address}/x.git', service: app}}\n"
        ),
    ];
    for file in files {
        let project = tempfile::tempdir().expect("a project");
        std::fs::write(project.path().join("compose.yaml"), &file).expect("a file");
        // The project cannot turn them on again.
        let on = "COMPOSE_EXPERIMENTAL_GIT_REMOTE=true\nCOMPOSE_EXPERIMENTAL_OCI_REMOTE=true\n";
        std::fs::write(project.path().join(".env"), on).expect("a file");
        for mode in ["running", "new"] {
            let mut target = target(&[(SERVICE, "app"), (MODE, mode)], Some(project.path()));
            target.kind = compose::KIND.into();
            VARIABLE.settle(&mut target.clone(), |target| {
                let form = Compose.form(&FormRequest {
                    target: target.clone(),
                    changed: None,
                    action: None,
                });
                let form = form.expect("a form");
                if form.probes.is_empty() {
                    Ok(())
                } else {
                    Err(form.probes)
                }
            });
            let message = VARIABLE.check(&target).expect_err("remote files");
            assert!(message.contains("remote address"), "{message}");
            let mut request = request(&target, &["true"]);
            (request.asked, request.preview) = (false, true);
            VARIABLE.launch(request.clone()).expect("a command to show");
            request.preview = false;
            VARIABLE.launch(request.clone()).expect_err("remote files");
            assert_eq!(listener.take(), Vec::<String>::new(), "{file}");

            request.asked = true;
            VARIABLE.launch(request).expect_err("nothing is there");
            assert_ne!(
                listener.take(),
                Vec::<String>::new(),
                "a run reads them: {file}"
            );
        }
    }
}
