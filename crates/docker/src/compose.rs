//! The plugin `neruvik.docker-compose`: a service of Compose files, in its running container or in
//! a new one for each run.
//!
//! `docker compose` reads the files, finds the containers and starts programs in them. `docker`
//! itself is used where Compose has nothing, what a container has mounted and the new container
//! of one run by its name, and to stop a program in a running one by its ID, which works also
//! when the files cannot be read any more.

use crate::client::{self, docker};
use crate::common::{self, text};
use crate::paths::{self, Mount};
use crate::process;
use crate::variables;
use neruvik_plugin_sdk::fields::{self, Field};
use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Exit, Form, FormRequest, Kind,
    Launch, Offer, Outcome, PathPair, PlaceReply, PlaceRequest, Probe, Provider, Summary, Target,
};
use neruvik_plugin_sdk::{Panel, ui};
use rust_i18n::t;
use serde::Deserialize;
use std::collections::BTreeMap;

pub use crate::common::{DIRECTORY, USER};

/// The ID of the plugin.
pub const ID: &str = "neruvik.docker-compose";
/// The kind of its targets.
pub const KIND: &str = "compose";

/// The settings.
pub const FILES: &str = "files";
pub const PROJECT: &str = "project";
pub const SERVICE: &str = "service";
pub const MODE: &str = "mode";
pub const START: &str = "start";

/// The values of [`MODE`].
const RUNNING: &str = "running";
const NEW: &str = "new";

/// The button that the offer of a failed check presses.
pub const START_ACTION: &str = "start";

const VERSION: &str = "compose";
const SERVICES: &str = "services";
const CONFIG: &str = "config";
const CONTAINERS: &str = "containers";
const INSPECT: &str = "inspect";
const READY: &str = "ready";
const VARIABLES: &str = "variables";
const RUN_HELP: &str = "run_help";
const UP: &str = "up";
/// For a Compose that cannot wait for a service.
const UP_PLAIN: &str = "up_plain";

/// How long starting a service may take, images and dependencies included.
const START_LIMIT: u64 = 300_000;
/// What Compose waits for a healthy service, a little less than that.
const WAIT_SECONDS: &str = "280";
/// How many services a list shows, and how many containers of one are looked at.
const MOST: usize = 200;
const REPLICAS: usize = 32;

/// What `docker inspect` tells about a container of a service.
const FACTS: &str = concat!(
    r#"{"id":{{json .Id}},"name":{{json .Name}},"status":{{json .State.Status}},"#,
    r#""directory":{{json .Config.WorkingDir}},"#,
    r#""number":{{json (index .Config.Labels "com.docker.compose.container-number")}},"#,
    r#""mounts":{{json .Mounts}}}"#
);
/// The label of a container that `docker compose run` made, which is not the service.
const ONE_OFF: &str = "com.docker.compose.oneoff=True";

/// A container of the service as `docker compose ps` lists it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Listed {
    #[serde(rename = "ID")]
    id: String,
    state: String,
    labels: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Facts {
    id: String,
    name: String,
    status: String,
    directory: String,
    number: String,
    mounts: Option<Vec<Mount>>,
}

/// The running container that programs go to: that with the lowest number.
#[derive(Debug)]
struct Container {
    /// The full ID, which reaches this container also when the files cannot be read any more.
    id: String,
    number: u32,
    name: String,
    directory: String,
    mounts: Vec<Mount>,
}

#[derive(Debug)]
enum State {
    Running(Container),
    Paused,
    Restarting,
    /// Stopped, or never made.
    Stopped,
}

/// What `docker compose config` tells about the service.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Config {
    name: String,
    services: BTreeMap<String, Service>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Service {
    working_dir: Option<String>,
    volumes: Option<Vec<Volume>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Volume {
    #[serde(rename = "type")]
    kind: String,
    source: Option<String>,
    target: String,
}

/// The provider of the plugin.
#[derive(Debug, Default)]
pub struct Compose;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Running,
    New,
}

fn mode(target: &Target) -> Mode {
    if target.setting(MODE) == NEW {
        Mode::New
    } else {
        Mode::Running
    }
}

/// Whether a run may start the service. On unless it was turned off, as the form shows it.
fn may_start(target: &Target) -> bool {
    target.setting(START) != "false"
}

/// The Compose files, or none for those that `docker compose` finds itself.
fn files(target: &Target) -> impl Iterator<Item = &str> {
    let files = target.setting(FILES).split(',').map(str::trim);
    files.filter(|file| !file.is_empty())
}

fn is_absolute(path: &str) -> bool {
    path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':')
}

/// Whether the name is one that Compose takes for a project.
fn is_project_name(name: &str) -> bool {
    let first = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    name.as_bytes().first().is_some_and(first)
        && name
            .bytes()
            .all(|byte| first(&byte) || matches!(byte, b'-' | b'_'))
}

/// Why the value of a field cannot be used. Checked before every command, because the settings can
/// come from a project that someone else made, and can be saved before the form answers.
fn problem(target: &Target, field: &str) -> Option<String> {
    let value = target.setting(field);
    let option = if field == FILES {
        files(target).any(client::is_option)
    } else {
        client::is_option(value)
    };
    if option {
        return client::option_error("-", &target.locale);
    }
    let key = match field {
        PROJECT if !value.is_empty() && !is_project_name(value) => "compose.error.project",
        SERVICE if value.is_empty() => "compose.error.no_service",
        DIRECTORY if !value.is_empty() && !value.starts_with('/') => "docker.error.directory",
        _ => return None,
    };
    Some(text(key, target))
}

/// Why the files cannot be found: nothing says where the project is, and a path needs it.
fn nowhere(target: &Target) -> Option<String> {
    let relative = files(target).next().is_none() || files(target).any(|file| !is_absolute(file));
    (target.place.root.is_none() && relative).then(|| text("compose.error.no_root", target))
}

/// Why no command of Compose can be run.
fn project_problem(target: &Target) -> Option<String> {
    let fields = [client::CONTEXT, FILES, PROJECT];
    let problem = fields.iter().find_map(|field| problem(target, field));
    problem.or_else(|| nowhere(target))
}

fn first_problem(target: &Target) -> Option<String> {
    let fields = [SERVICE, USER, DIRECTORY];
    let problem = || fields.iter().find_map(|field| problem(target, field));
    project_problem(target).or_else(problem)
}

/// The field with why its value cannot be used. One that is still empty is not marked.
fn marked(field: Field, target: &Target) -> Field {
    let id = field.id().to_owned();
    match problem(target, &id).filter(|_| !target.setting(&id).is_empty()) {
        Some(error) => field.error(error),
        None => field,
    }
}

/// The switches of Compose for files that `include`, `extends` or `-f` take from Git or a
/// registry. Compose puts variables of its environment into their addresses.
const REMOTE_FILES: [&str; 2] = [
    "COMPOSE_EXPERIMENTAL_GIT_REMOTE",
    "COMPOSE_EXPERIMENTAL_OCI_REMOTE",
];

/// Which files Compose may read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// Those of this place. Looking at the settings of a project that someone else made contacts
    /// no address that it names.
    Local,
    /// Also remote ones: the person asked for a run, a check or the start of the service.
    Remote,
}

impl Reach {
    fn asked(asked: bool) -> Self {
        if asked { Self::Remote } else { Self::Local }
    }
}

/// `docker compose` with the context, the files and the name of the project, in its directory.
fn compose(target: &Target, reach: Reach) -> Command {
    let mut command = docker(target).arg("compose");
    if reach == Reach::Local {
        // They count more than an `.env` of the project.
        for switch in REMOTE_FILES {
            command = command.variable(switch, "false");
        }
    }
    for file in files(target) {
        command = command.args(["-f", file]);
    }
    let project = target.setting(PROJECT);
    if !project.is_empty() {
        command = command.args(["-p", project]);
    }
    command.directory.clone_from(&target.place.root);
    command
}

/// The words that the editor shows for [`compose`].
fn shown(target: &Target) -> Vec<String> {
    let command = compose(target, Reach::Local);
    std::iter::once(command.program)
        .chain(command.args)
        .collect()
}

/// With the services of every profile: one that has a profile can be chosen too.
fn every_profile(target: &Target, reach: Reach) -> Command {
    compose(target, reach).args(["--profile", "*", "config"])
}

fn version_probe(target: &Target) -> Probe {
    let command = docker(target).args(["compose", "version"]);
    Probe::new(VERSION, command)
}

fn services_probe(target: &Target, reach: Reach) -> Probe {
    Probe::new(SERVICES, every_profile(target, reach).arg("--services"))
}

fn config_probe(target: &Target, reach: Reach) -> Probe {
    let command = every_profile(target, reach).args(["--format", "json", target.setting(SERVICE)]);
    Probe::new(CONFIG, command)
}

fn containers_probe(target: &Target, reach: Reach) -> Probe {
    let list = ["ps", "-a", "--format", "json", target.setting(SERVICE)];
    Probe::new(CONTAINERS, compose(target, reach).args(list))
}

/// Why the `docker` command has no `compose`. None when it has it.
fn no_compose(outcome: &Outcome, locale: &str) -> Option<String> {
    let missing = |stderr: &str| {
        // Docker 29 and older versions of its command line.
        ["unknown command", "is not a docker command"]
            .iter()
            .any(|text| stderr.contains(text))
    };
    match outcome {
        Outcome::Exited {
            code: Some(code),
            stderr,
            ..
        } if *code != 0 && *code != 127 && missing(stderr) => {
            Some(t!("compose.error.missing", locale = locale).into_owned())
        }
        outcome => client::refusal(outcome, locale),
    }
}

/// Whether Compose refused the files because [`compose`] kept it from reading remote ones.
fn needs_remote(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Exited { code: Some(code), stderr, .. }
        if *code != 0 && REMOTE_FILES.iter().any(|switch| stderr.contains(switch)))
}

/// Why Compose cannot use the files.
fn unusable_files(outcome: &Outcome, reach: Reach, locale: &str) -> Option<String> {
    match outcome {
        Outcome::Exited { code: Some(0), .. } => None,
        // Otherwise the person turned them off, and the message of Compose says it.
        outcome if reach == Reach::Local && needs_remote(outcome) => {
            Some(t!("compose.error.remote", locale = locale).into_owned())
        }
        Outcome::Exited { stderr, .. } if stderr.contains("no configuration file provided") => {
            Some(t!("compose.error.no_files", locale = locale).into_owned())
        }
        Outcome::Exited {
            code: Some(code),
            stderr,
            ..
        } if *code != 127 && !client::reason(stderr).is_empty() => {
            let reason = client::reason(stderr);
            Some(t!("compose.error.invalid", locale = locale, reason = reason).into_owned())
        }
        outcome => client::refusal(outcome, locale),
    }
}

/// The names of the services, once they are known.
fn services(target: &Target, reach: Reach) -> Option<Result<Vec<String>, String>> {
    let outcome = target.result(SERVICES)?;
    if let Some(reason) = unusable_files(outcome, reach, &target.locale) {
        return Some(Err(reason));
    }
    let lines = outcome.output().unwrap_or_default().lines().map(str::trim);
    let names = lines.filter(|name| !name.is_empty()).take(MOST);
    Some(Ok(names.map(str::to_owned).collect()))
}

/// The containers of the service. Older versions of Compose write one array, not a line each.
fn listed(output: &str) -> Vec<Listed> {
    if output.trim_start().starts_with('[') {
        return serde_json::from_str(output).unwrap_or_default();
    }
    client::lines(output)
}

/// What the service does, or the probes that are still needed for it.
fn state(target: &Target, reach: Reach) -> Result<Result<State, String>, Box<Probe>> {
    let Some(outcome) = target.result(CONTAINERS) else {
        return Err(Box::new(containers_probe(target, reach)));
    };
    let Some(output) = outcome.output() else {
        let reason = client::refusal(outcome, &target.locale);
        return Ok(Err(reason.unwrap_or_default()));
    };
    let mut containers = listed(output);
    containers.retain(|container| !container.labels.contains(ONE_OFF));
    let is = |state: &str| containers.iter().any(|container| container.state == state);
    let running: Vec<&str> = containers
        .iter()
        .filter(|container| container.state == "running" && !client::is_option(&container.id))
        .map(|container| container.id.as_str())
        .take(REPLICAS)
        .collect();
    if running.is_empty() {
        return Ok(Ok(if is("paused") {
            State::Paused
        } else if is("restarting") {
            State::Restarting
        } else {
            State::Stopped
        }));
    }
    let Some(outcome) = target.result(INSPECT) else {
        let command = docker(target).args(["inspect", "--type", "container", "--format", FACTS]);
        return Err(Box::new(Probe::new(INSPECT, command.args(running))));
    };
    // A container that went away makes the command fail, and the others are still told.
    let output = match outcome {
        Outcome::Exited { stdout, .. } => stdout.as_str(),
        _ => "",
    };
    let found = client::lines::<Facts>(output)
        .into_iter()
        .filter(|facts| facts.status == "running" && !facts.id.is_empty())
        .filter(|facts| !client::is_option(&facts.id))
        .filter_map(|facts| {
            Some(Container {
                id: facts.id,
                number: facts.number.parse().ok()?,
                name: facts.name.trim_start_matches('/').to_owned(),
                directory: facts.directory,
                mounts: facts.mounts.unwrap_or_default(),
            })
        })
        .min_by_key(|container| container.number);
    Ok(match found {
        Some(container) => Ok(State::Running(container)),
        None => Err(client::refusal(outcome, &target.locale)
            .unwrap_or_else(|| text("docker.error.silent", target))),
    })
}

fn config(target: &Target) -> Option<Config> {
    serde_json::from_str(target.result(CONFIG)?.output()?).ok()
}

/// What starting the service needs next.
enum Start {
    Ask(Probe),
    Failed(String),
    Done,
}

/// `docker compose up` for the service, which leaves containers that exist as they are.
fn start(target: &Target) -> Start {
    let probe = |id: &str, wait: &[&str]| {
        let command = compose(target, Reach::Remote)
            .args(["up", "-d", "--no-recreate", "--quiet-pull"])
            .args(wait.iter().copied())
            .arg(target.setting(SERVICE));
        let mut probe = Probe::new(id, command);
        probe.effect = true;
        probe.timeout_ms = START_LIMIT;
        Start::Ask(probe)
    };
    let end = |outcome: &Outcome| match outcome {
        Outcome::Exited { code: Some(0), .. } => Start::Done,
        Outcome::TimedOut => Start::Failed(text("compose.error.slow", target)),
        outcome => {
            let reason = match outcome {
                Outcome::Exited { stderr, .. } => client::reason(stderr),
                _ => client::refusal(outcome, &target.locale).unwrap_or_default(),
            };
            let message = t!(
                "compose.error.start",
                locale = &target.locale,
                name = target.setting(SERVICE),
                reason = reason
            );
            Start::Failed(message.into_owned())
        }
    };
    let cannot_wait = |outcome: &Outcome| matches!(outcome, Outcome::Exited { stderr, .. } if stderr.contains("unknown flag: --wait"));
    match target.result(UP) {
        None => probe(UP, &["--wait", "--wait-timeout", WAIT_SECONDS]),
        Some(outcome) if cannot_wait(outcome) => match target.result(UP_PLAIN) {
            None => probe(UP_PLAIN, &[]),
            Some(outcome) => end(outcome),
        },
        Some(outcome) => end(outcome),
    }
}

/// The variables that the Compose files read from the environment of the client. A version of
/// Compose that cannot tell them gives none.
fn interpolated(outcome: &Outcome) -> Vec<String> {
    let lines = outcome.output().unwrap_or_default().lines().skip(1);
    let names = lines.filter_map(|line| line.split_whitespace().next());
    names.map(str::to_owned).collect()
}

/// The pairs of directories that the volumes of the service give.
fn found_paths(target: &Target) -> Vec<PathPair> {
    let Some(root) = target
        .place
        .root
        .as_deref()
        .filter(|_| !client::is_remote(target))
    else {
        return Vec::new();
    };
    let running = match state(target, Reach::Local) {
        Ok(Ok(State::Running(container))) if mode(target) == Mode::Running => {
            Some(container.mounts)
        }
        _ => None,
    };
    let mounts = running.unwrap_or_else(|| {
        let service =
            config(target).and_then(|mut config| config.services.remove(target.setting(SERVICE)));
        let volumes = service.and_then(|service| service.volumes);
        let mount = |volume: Volume| Mount {
            kind: volume.kind,
            source: volume.source.unwrap_or_default(),
            destination: volume.target,
        };
        volumes.unwrap_or_default().into_iter().map(mount).collect()
    });
    let origin = text("compose.paths.volume", target);
    paths::from_mounts(&mounts, root, target.place.os, &origin)
}

/// The directory that the image or the files give a program.
fn own_directory(target: &Target) -> Option<String> {
    let running = match state(target, Reach::Local) {
        Ok(Ok(State::Running(container))) if mode(target) == Mode::Running => {
            Some(container.directory)
        }
        _ => None,
    };
    let configured = || {
        config(target)?
            .services
            .remove(target.setting(SERVICE))?
            .working_dir
    };
    running.filter(|path| !path.is_empty()).or_else(configured)
}

/// The field with the service, and what the form needs to know about it.
fn service_field(request: &FormRequest, probes: &mut Vec<Probe>) -> Field {
    let target = &request.target;
    let locale = &target.locale;
    // A click on the offer to start the service.
    let reach = Reach::asked(request.action.is_some());
    let service = target.setting(SERVICE);
    let field = fields::select(SERVICE, text("compose.service", target))
        .description(text("compose.service.note", target))
        .refresh();
    let chosen = || (!service.is_empty()).then(|| (service.to_owned(), String::new()));
    if target.place.name.is_none() && !target.setting(client::THROUGH).is_empty() {
        // Nobody can look into that place now, which is not the fault of the files.
        return field.options(chosen()).loading();
    }
    if let Some(reason) = project_problem(target) {
        return field.options(chosen()).editable().failed(reason);
    }
    if target.result(VERSION).is_none() {
        probes.push(version_probe(target));
    }
    let Some(listed) = services(target, reach) else {
        probes.push(services_probe(target, reach));
        return field.options(chosen()).loading();
    };
    let version = target.result(VERSION);
    let broken = version.and_then(|outcome| no_compose(outcome, locale));
    let names = match (broken, listed) {
        (Some(reason), _) | (None, Err(reason)) => {
            return field.options(chosen()).editable().failed(reason);
        }
        (None, Ok(names)) => names,
    };
    let known = names.iter().any(|name| name == service);
    let options = names.into_iter().map(|name| (name, String::new()));
    let field = field.options(options);
    if let Some(error) = problem(target, SERVICE).filter(|_| !service.is_empty()) {
        return field.error(error);
    }
    if service.is_empty() {
        return field;
    }
    if !known {
        let message = t!("compose.error.unknown", locale = locale, name = service);
        return field.error(message.into_owned());
    }
    if target.result(CONFIG).is_none() {
        probes.push(config_probe(target, reach));
    }
    if let Err(probe) = state(target, reach) {
        probes.push(*probe);
    }
    if mode(target) == Mode::Running && request.action.as_deref() == Some(START_ACTION) {
        match start(target) {
            Start::Ask(probe) => probes.push(probe),
            // A dependency that ran to its end makes `--wait` fail, and the service still runs.
            Start::Failed(message) if matches!(state(target, reach), Ok(Ok(State::Stopped))) => {
                return field.error(message);
            }
            Start::Failed(_) | Start::Done => {}
        }
    }
    field
}

/// The value that the directory gets because another service was chosen.
fn dependent_directory(request: &FormRequest) -> Option<String> {
    if request.changed.as_deref() != Some(SERVICE) {
        return None;
    }
    let target = &request.target;
    let project = paths::map(&found_paths(target), ".");
    project.or_else(|| own_directory(target))
}

fn view(request: &FormRequest, probes: &mut Vec<Probe>) -> ui::View {
    let target = &request.target;
    let context = client::context_field(target, probes);
    let modes = [
        (RUNNING, text("compose.mode.running", target)),
        (NEW, text("compose.mode.new", target)),
    ];
    let files = fields::text(FILES, text("compose.files", target))
        .hint("compose.yaml")
        .refresh();
    let service = service_field(request, probes);
    let name = config(target).map_or_else(String::new, |config| config.name);
    let project = fields::text(PROJECT, text("compose.project", target))
        .hint(name)
        .refresh();
    let mut panel = Panel::new(KIND, 1)
        .field(client::through_field(&target.locale))
        .field(context)
        .field(marked(files, target))
        .field(marked(project, target))
        .field(service)
        .field(fields::choice(MODE, text("docker.mode", target), modes).refresh());
    if mode(target) == Mode::Running {
        let switch = fields::switch(START, text("compose.start", target), true);
        panel = panel.field(switch.refresh());
    }
    let user = fields::text(USER, text("docker.user", target)).refresh();
    let directory = fields::text(DIRECTORY, text("docker.directory", target))
        .hint(own_directory(target).unwrap_or_default())
        .refresh();
    let row = [marked(user, target), marked(directory, target)];
    panel = panel.row("place", text("docker.place", target), row);
    if let Some(value) = dependent_directory(request) {
        panel = panel.set(DIRECTORY, value);
    }
    if client::loses_context(request) {
        panel = panel.set(client::CONTEXT, "");
    }
    panel.build()
}

fn summary(target: &Target) -> Summary {
    match mode(target) {
        Mode::Running => Summary {
            title: common::title(
                target,
                "compose.summary.running",
                "compose.summary.at",
                "compose.summary.elsewhere",
            ),
            variant: String::new(),
            step: text("compose.step.service", target),
        },
        Mode::New => Summary {
            title: text("compose.summary.new", target),
            variant: text("docker.step.new", target),
            step: text("docker.step.new", target),
        },
    }
}

/// What the plugin is asked about.
#[derive(Clone, Copy)]
enum Purpose<'a> {
    Check { asked: bool },
    Command(&'a CommandRequest),
}

enum Unready {
    Probes(Vec<Probe>),
    Failed(String, Option<Offer>),
}

/// What a program can rely on.
struct Ready {
    detail: String,
    /// The running container, unless a run starts the service or makes a new container.
    container: Option<Container>,
    /// Variables that the Compose files read.
    interpolated: Vec<String>,
    /// Whether `run` can leave the dependencies that exist as they are.
    keeps_dependencies: bool,
}

fn failed(message: impl Into<String>) -> Unready {
    Unready::Failed(message.into(), None)
}

/// Whether a program can run in the directory of the target, or the probes that tell it.
fn verify(target: &Target, directory: &str, purpose: Purpose<'_>) -> Result<Ready, Unready> {
    let locale = &target.locale;
    if let Some(error) = first_problem(target) {
        return Err(failed(error));
    }
    let running = mode(target) == Mode::Running;
    let service = target.setting(SERVICE);
    let (request, asked) = match purpose {
        Purpose::Command(request) => (Some(request), request.asked),
        Purpose::Check { asked } => (None, asked),
    };
    let reach = Reach::asked(asked);
    let reads = request.is_some_and(|request| !request.variables.is_empty());
    let mut probes = Vec::new();
    let mut ask = |probe: Probe| {
        if target.result(&probe.id).is_none() {
            probes.push(probe);
        }
    };
    ask(client::contexts_probe());
    ask(client::engine_probe(target));
    ask(version_probe(target));
    ask(services_probe(target, reach));
    if running {
        ask(containers_probe(target, reach));
    }
    if !running && request.is_some() {
        let help = docker(target).args(["compose", "run", "--help"]);
        ask(Probe::new(RUN_HELP, help));
    }
    if reads {
        ask(Probe::new(
            VARIABLES,
            every_profile(target, reach).arg("--variables"),
        ));
    }
    // Without `docker` or Compose the others say nothing that helps.
    let compose_broken = target.result(VERSION).and_then(|v| no_compose(v, locale));
    if let Some(reason) = compose_broken {
        return Err(failed(reason));
    }
    let Some(engine) = client::engine(target).filter(|_| probes.is_empty()) else {
        return Err(Unready::Probes(probes));
    };
    let version = engine.map_err(failed)?;
    let mut ready = Ready {
        detail: t!("docker.ready", locale = locale, version = version).into_owned(),
        container: None,
        interpolated: target.result(VARIABLES).map_or_else(Vec::new, interpolated),
        keeps_dependencies: target
            .result(RUN_HELP)
            .and_then(Outcome::output)
            .is_some_and(|help| help.contains("--no-recreate")),
    };
    let unread = target.result(SERVICES).is_some_and(needs_remote) && reach == Reach::Local;
    if unread && request.is_some_and(|request| request.preview) {
        // What a run starts can be shown also when only the run reads the files.
        return Ok(ready);
    }
    let names = services(target, reach).unwrap_or_else(|| Ok(Vec::new()));
    if !names.map_err(failed)?.iter().any(|name| name == service) {
        let message = t!("compose.error.unknown", locale = locale, name = service);
        return Err(failed(message));
    }
    if !running {
        return Ok(ready);
    }
    let named = |key: &str| failed(t!(key, locale = locale, name = service));
    let container = match state(target, reach) {
        Err(probe) => return Err(Unready::Probes(vec![*probe])),
        Ok(Err(reason)) => return Err(failed(reason)),
        Ok(Ok(State::Running(container))) => container,
        Ok(Ok(State::Paused)) => return Err(named("compose.error.paused")),
        Ok(Ok(State::Restarting)) => return Err(named("compose.error.restarting")),
        Ok(Ok(State::Stopped)) => {
            if !may_start(target) {
                let offer = Offer {
                    action: START_ACTION.into(),
                    label: text("compose.start.offer", target),
                };
                let message = t!("compose.error.stopped", locale = locale, name = service);
                return Err(Unready::Failed(message.into_owned(), Some(offer)));
            }
            return match request {
                // Neither a check nor the command in the editor starts anything.
                None => {
                    let detail = t!("compose.ready.starts", locale = locale, name = service);
                    ready.detail = detail.into_owned();
                    Ok(ready)
                }
                Some(request) if request.preview => Ok(ready),
                Some(_) => Err(match start(target) {
                    Start::Ask(probe) => Unready::Probes(vec![probe]),
                    Start::Failed(message) => failed(message),
                    Start::Done => named("compose.error.stopped"),
                }),
            };
        }
    };
    let Some(outcome) = target.result(READY) else {
        let exec = exec(target, reach, container.number);
        let command = process::ready(exec, directory);
        return Err(Unready::Probes(vec![Probe::new(READY, command)]));
    };
    if let Some(message) = common::unready(outcome, &container.name, directory, target) {
        return Err(failed(message));
    }
    ready.container = Some(container);
    Ok(ready)
}

/// `docker compose exec` in one container of the service, as the user of the target, up to the
/// name of the service.
fn exec(target: &Target, reach: Reach, number: u32) -> Command {
    let command = compose(target, reach).args(["exec", "-T", "--index", &number.to_string()]);
    match target.setting(USER) {
        "" => command,
        user => command.args(["-u", user]),
    }
    .arg(target.setting(SERVICE))
}

/// `docker exec` in the container with this ID, as the user of the target, up to the ID.
fn direct(target: &Target, id: &str) -> Command {
    let command = docker(target).arg("exec");
    match target.setting(USER) {
        "" => command,
        user => command.args(["-u", user]),
    }
    .arg(id)
}

fn launch(request: &CommandRequest, directory: &str, ready: &Ready) -> Launch {
    let target = &request.target;
    let (run, new) = (&request.run, mode(target) == Mode::New);
    let name = format!("neruvik-{run}");
    // A run that has to start the service goes to the first container.
    let number = ready.container.as_ref().map_or(1, |found| found.number);
    let start: &[&str] = match (new, ready.keeps_dependencies) {
        (true, true) => &["run", "--rm", "-T", "--no-recreate"],
        (true, false) => &["run", "--rm", "-T"],
        (false, _) => &["exec", "-T"],
    };
    let mut options = Vec::new();
    let mut option = |name: &str, value: &str| {
        if !value.is_empty() {
            options.extend([name.to_owned(), value.to_owned()]);
        }
    };
    option("-u", target.setting(USER));
    // Where the program starts anyway needs no option.
    let own = ready.container.as_ref().map(|found| &*found.directory);
    if own != Some(directory) {
        option("-w", directory);
    }
    let end = [target.setting(SERVICE), &request.program];
    let command = compose(target, Reach::asked(request.asked)).args(start.iter().copied());
    let command = if new {
        command.args(["--name", &name])
    } else {
        command.args(["--index", &number.to_string()])
    }
    .args(options.clone());
    let command = if new {
        command
    } else {
        command.args(process::mark(run))
    };
    let command = variables::pass_but(command, &request.variables, &ready.interpolated)
        .args(end)
        .args(request.args.iter().cloned());
    let display = shown(target)
        .into_iter()
        .chain(start.iter().map(|&word| word.to_owned()))
        .chain(options)
        .chain(variables::shown(&request.variables))
        .chain(end.map(str::to_owned))
        .chain(request.args.iter().cloned())
        .collect();
    let (stop, cleanup) = if new {
        // Compose has no command for one container of `run`.
        process::new_container(&docker(target), &name, true)
    } else if let Some(container) = &ready.container {
        // Not through Compose: the files may be half edited when the person stops the program.
        let exec = || direct(target, &container.id);
        let cleanup = process::cleanup(exec(), run);
        (vec![process::stop(exec(), run)], vec![cleanup])
    } else {
        // Only the command that the editor shows has no container, and nothing runs it.
        (Vec::new(), Vec::new())
    };
    // `docker compose run` ends with 1 for every failure of its own, as programs do.
    let exits: Vec<Exit> = if new {
        Vec::new()
    } else {
        common::exec_exits(request)
    };
    Launch {
        command,
        display,
        stop,
        cleanup,
        exits,
    }
}

impl Provider for Compose {
    fn kinds(&self, locale: &str) -> Vec<Kind> {
        vec![Kind {
            id: KIND.into(),
            name: "Docker Compose".into(),
            short_name: Some("Compose".into()),
            description: t!("compose.description", locale = locale).into_owned(),
            badge: "DC".into(),
            through_field: Some(client::THROUGH.into()),
            ..Kind::default()
        }]
    }

    fn form(&self, request: &FormRequest) -> Result<Form, String> {
        let mut probes = Vec::new();
        let view = view(request, &mut probes);
        Ok(Form {
            view: Some(view),
            summary: summary(&request.target),
            paths: found_paths(&request.target),
            probes,
            ..Form::default()
        })
    }

    fn check(&self, request: &CheckRequest) -> Check {
        let target = &request.target;
        match verify(
            target,
            target.setting(DIRECTORY),
            Purpose::Check {
                asked: request.asked,
            },
        ) {
            Ok(ready) => Check::Ok {
                detail: ready.detail,
            },
            Err(Unready::Probes(probes)) => Check::Probes { probes },
            Err(Unready::Failed(message, offer)) => Check::Failed { message, offer },
        }
    }

    fn place(&self, request: &PlaceRequest) -> PlaceReply {
        common::place(request, problem(&request.target, DIRECTORY))
    }

    fn command(&self, request: &CommandRequest) -> CommandReply {
        let directory = match common::mapped_directory(request) {
            Ok(directory) => directory,
            Err(message) => return CommandReply::Failed { message },
        };
        match verify(&request.target, &directory, Purpose::Command(request)) {
            Ok(ready) => {
                let new = mode(&request.target) == Mode::New;
                common::launched(request, new, launch(request, &directory, &ready))
            }
            Err(Unready::Probes(probes)) => CommandReply::Probes { probes },
            Err(Unready::Failed(message, _)) => CommandReply::Failed { message },
        }
    }
}

#[cfg(test)]
mod tests;
