//! The plugin `neruvik.docker`: a container that is running, or a new one for each run.

use crate::client::{self, LINES, docker};
use crate::paths::{self, Mount};
use crate::process::{self, Lack};
use crate::variables;
use neruvik_plugin_sdk::fields::{self, Field};
use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, Exit, Form, FormRequest,
    Kind, Launch, Outcome, PathPair, Probe, Provider, Summary, Target,
};
use neruvik_plugin_sdk::{Panel, ui};
use rust_i18n::t;
use serde::Deserialize;
use std::collections::BTreeSet;

/// The ID of the plugin.
pub const ID: &str = "neruvik.docker";
/// The kind of its targets.
pub const KIND: &str = "docker";

/// The settings.
pub const MODE: &str = "mode";
pub const CONTAINER: &str = "container";
pub const IMAGE: &str = "image";
pub const NETWORK: &str = "network";
pub const REMOVE: &str = "remove";
pub const USER: &str = "user";
pub const DIRECTORY: &str = "directory";

/// The values of [`MODE`].
const RUNNING: &str = "running";
const NEW: &str = "new";

/// Where a new container has the project unless the person chooses another directory.
const HOME: &str = "/app";
/// How many containers or networks a list shows.
const MOST: usize = 200;
/// How long `docker stop` waits before it kills, in seconds.
const GRACE: &str = "3";

const CONTAINERS: &str = "containers";
const NETWORKS: &str = "networks";
/// Only the names: everything about hundreds of containers would be cut off.
const NAMES: &str = r#"{"Names":{{json .Names}}}"#;
const INSPECT: &str = "inspect";
const READY: &str = "ready";

/// What `docker inspect` tells about a container.
const FACTS: &str = concat!(
    r#"{"status":{{json .State.Status}},"directory":{{json .Config.WorkingDir}},"#,
    r#""mounts":{{json .Mounts}}}"#
);

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Facts {
    status: String,
    directory: String,
    mounts: Option<Vec<Mount>>,
}

/// The provider of the plugin.
#[derive(Debug, Default)]
pub struct Docker;

/// Where the programs run.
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

fn text(key: &str, target: &Target) -> String {
    t!(key, locale = &target.locale).into_owned()
}

/// Why the value of a field cannot be used. Checked before every command, because the settings can
/// come from a project that someone else made, and can be saved before the form answers.
fn problem(target: &Target, field: &str) -> Option<String> {
    let value = target.setting(field);
    if let Some(error) = client::option_error(value, &target.locale) {
        return Some(error);
    }
    let key = match (field, mode(target)) {
        (CONTAINER, Mode::Running) if value.is_empty() => "docker.error.no_container",
        (IMAGE, Mode::New) if value.is_empty() => "docker.error.no_image",
        (IMAGE, _) if value.contains(char::is_whitespace) => "docker.error.image",
        (DIRECTORY, Mode::New) if value.trim_end_matches('/').is_empty() => {
            "docker.error.no_directory"
        }
        (DIRECTORY, _) if !value.is_empty() && !value.starts_with('/') => "docker.error.directory",
        _ => return None,
    };
    Some(text(key, target))
}

fn first_problem(target: &Target) -> Option<String> {
    let used: &[&str] = match mode(target) {
        Mode::Running => &[client::CONTEXT, CONTAINER, USER, DIRECTORY],
        Mode::New => &[client::CONTEXT, IMAGE, NETWORK, USER, DIRECTORY],
    };
    used.iter().find_map(|field| problem(target, field))
}

/// The field with why its value cannot be used. One that is still empty is not marked.
fn marked(field: Field, target: &Target) -> Field {
    let id = field.id().to_owned();
    match problem(target, &id).filter(|_| !target.setting(&id).is_empty()) {
        Some(error) => field.error(error),
        None => field,
    }
}

fn inspect_probe(target: &Target) -> Probe {
    let command = docker(target).args(["inspect", "--type", "container", "--format", FACTS]);
    Probe::new(INSPECT, command.arg(target.setting(CONTAINER)))
}

fn facts(target: &Target) -> Option<Facts> {
    serde_json::from_str(target.result(INSPECT)?.output()?).ok()
}

/// A probe that lists something of the engine, and the field with what it found.
fn list(
    target: &Target,
    id: &str,
    args: &[&str],
    field: Field,
    first: &[(&str, String)],
) -> Listed {
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "PascalCase", default)]
    struct Item {
        name: String,
        /// Containers have this one. An older name for a link comes after a comma.
        names: String,
    }
    let first = first
        .iter()
        .map(|(value, label)| ((*value).to_owned(), label.clone()));
    let Some(outcome) = target.result(id) else {
        let command = docker(target).args(args.iter().copied());
        return Listed {
            field: field.options(first).loading(),
            probe: Some(Probe::new(id, command)),
        };
    };
    let field = if let Some(reason) = client::refusal(outcome, &target.locale) {
        // The name can still be typed.
        field.options(first).editable().failed(reason)
    } else {
        let items: Vec<Item> = client::lines(outcome.output().unwrap_or_default());
        let names: BTreeSet<String> = items
            .into_iter()
            .map(|item| {
                let name = item.names.split(',').find(|name| !name.contains('/'));
                name.filter(|name| !name.is_empty())
                    .map_or(item.name, str::to_owned)
            })
            .filter(|name| !name.is_empty())
            .take(MOST)
            .collect();
        field.options(first.chain(names.into_iter().map(|name| (name, String::new()))))
    };
    Listed { field, probe: None }
}

struct Listed {
    field: Field,
    probe: Option<Probe>,
}

/// The pairs of directories that the target has by itself.
fn found_paths(target: &Target) -> Vec<PathPair> {
    let Some(root) = target
        .place
        .root
        .as_deref()
        .filter(|_| !client::is_remote(target))
    else {
        return Vec::new();
    };
    if mode(target) == Mode::New {
        let directory = new_directory(target);
        let pair = PathPair {
            project: ".".into(),
            target: directory.to_owned(),
            origin: text("docker.paths.new", target),
        };
        let usable = problem(target, DIRECTORY).is_none() || directory != target.setting(DIRECTORY);
        return usable.then_some(pair).into_iter().collect();
    }
    let mounts = facts(target).and_then(|facts| facts.mounts);
    let origin = text("docker.paths.mount", target);
    paths::from_mounts(&mounts.unwrap_or_default(), root, target.place.os, &origin)
}

/// The directory of a new container for the form: a target that was just added has none yet.
fn new_directory(target: &Target) -> &str {
    if target.settings.contains_key(DIRECTORY) {
        target.setting(DIRECTORY)
    } else {
        HOME
    }
}

/// The value that the directory gets because another field changed.
fn dependent_directory(request: &FormRequest) -> Option<String> {
    let target = &request.target;
    match request.changed.as_deref()? {
        MODE if mode(target) == Mode::New && target.setting(DIRECTORY).is_empty() => {
            Some(HOME.into())
        }
        CONTAINER if mode(target) == Mode::Running => {
            let facts = facts(target)?;
            let project = paths::map(&found_paths(target), ".");
            project.or(Some(facts.directory).filter(|path| !path.is_empty()))
        }
        _ => None,
    }
}

fn view(request: &FormRequest, probes: &mut Vec<Probe>) -> ui::View {
    let target = &request.target;
    let modes = [
        (RUNNING, text("docker.mode.running", target)),
        (NEW, text("docker.mode.new", target)),
    ];
    let mut panel = Panel::new(KIND, 1)
        .field(client::through_field(&target.locale))
        .field(client::context_field(target, probes))
        .field(fields::choice(MODE, text("docker.mode", target), modes).refresh());
    let directory = fields::text(DIRECTORY, text("docker.directory", target)).refresh();
    let directory = match mode(target) {
        Mode::Running => {
            let field = fields::select(CONTAINER, text("docker.container", target))
                .description(text("docker.container.note", target))
                .refresh();
            let args = ["ps", "--format", NAMES];
            let listed = list(target, CONTAINERS, &args, field, &[]);
            probes.extend(listed.probe);
            panel = panel.field(marked(listed.field, target));
            if problem(target, CONTAINER).is_none() && target.result(INSPECT).is_none() {
                probes.push(inspect_probe(target));
            }
            directory.hint(facts(target).map_or_else(String::new, |facts| facts.directory))
        }
        Mode::New => {
            let image = fields::text(IMAGE, text("docker.image", target)).hint("php:8.4-cli");
            let network = fields::select(NETWORK, text("docker.network", target)).refresh();
            let args = ["network", "ls", "--format", LINES];
            let default = [("", text("docker.network.default", target))];
            let listed = list(target, NETWORKS, &args, network, &default);
            probes.extend(listed.probe);
            let remove = fields::switch(REMOVE, text("docker.remove", target), true);
            panel = panel
                .field(marked(image.refresh(), target))
                .field(marked(listed.field, target))
                .field(remove);
            directory.initial(HOME)
        }
    };
    let user = fields::text(USER, text("docker.user", target)).refresh();
    let row = [marked(user, target), marked(directory, target)];
    panel = panel.row("place", text("docker.place", target), row);
    if let Some(value) = dependent_directory(request) {
        panel = panel.set(DIRECTORY, value);
    }
    panel.build()
}

fn summary(target: &Target) -> Summary {
    let here = target.setting(client::THROUGH).is_empty() && !client::is_remote(target);
    match mode(target) {
        Mode::Running => Summary {
            title: text(
                if here {
                    "docker.summary.running"
                } else {
                    "docker.summary.elsewhere"
                },
                target,
            ),
            variant: String::new(),
            step: text("docker.step.running", target),
        },
        Mode::New => Summary {
            title: text("docker.summary.new", target),
            variant: text("docker.step.new", target),
            step: text("docker.step.new", target),
        },
    }
}

/// `docker exec` as the user of the target, up to the name of the container.
fn exec(target: &Target) -> Command {
    let command = docker(target).arg("exec");
    match target.setting(USER) {
        "" => command,
        user => command.args(["-u", user]),
    }
    .arg(target.setting(CONTAINER))
}

/// Whether a program can run in the directory of the target, or the probes that tell it.
fn verify(target: &Target, directory: &str) -> Result<String, Unready> {
    let locale = &target.locale;
    if let Some(error) = first_problem(target) {
        return Err(Unready::Failed(error));
    }
    let running = mode(target) == Mode::Running;
    let network = target.setting(NETWORK);
    let mut probes = Vec::new();
    let mut ask = |probe: Probe| {
        if target.result(&probe.id).is_none() {
            probes.push(probe);
        }
    };
    ask(client::contexts_probe());
    ask(client::engine_probe(target));
    if running {
        ask(inspect_probe(target));
    } else if !network.is_empty() {
        let args = ["network", "inspect", "--format", "{{.Name}}", network];
        ask(Probe::new("network", docker(target).args(args)));
    }
    let Some(engine) = client::engine(target).filter(|_| probes.is_empty()) else {
        return Err(Unready::Probes(probes));
    };
    let version = engine.map_err(Unready::Failed)?;
    let detail = t!("docker.ready", locale = locale, version = version).into_owned();
    if !running {
        if target.place.root.is_none() && !client::is_remote(target) {
            return Err(Unready::Failed(text("docker.error.no_root", target)));
        }
        if !network.is_empty() && target.result("network").and_then(Outcome::output).is_none() {
            let message = t!("docker.error.network", locale = locale, name = network);
            return Err(Unready::Failed(message.into_owned()));
        }
        return Ok(detail);
    }
    let name = target.setting(CONTAINER);
    let failed = |key: &str| Unready::Failed(t!(key, locale = locale, name = name).into_owned());
    let facts = facts(target).ok_or_else(|| failed("docker.error.gone"))?;
    match facts.status.as_str() {
        "running" => {}
        "paused" => return Err(failed("docker.error.paused")),
        "restarting" => return Err(failed("docker.error.restarting")),
        _ => return Err(failed("docker.error.stopped")),
    }
    // Neruvik keeps results by ID and command, so a check asks once for a directory.
    let Some(outcome) = target.result(READY) else {
        let command = process::ready(exec(target), directory);
        return Err(Unready::Probes(vec![Probe::new(READY, command)]));
    };
    Err(Unready::Failed(match process::lack(outcome) {
        None => return Ok(detail),
        Some(Lack::Shell) => t!("docker.error.shell", locale = locale, name = name).into_owned(),
        Some(Lack::Directory) => t!(
            "docker.error.missing_directory",
            locale = locale,
            directory = directory
        )
        .into_owned(),
        Some(Lack::User) => {
            let user = target.setting(USER);
            t!("docker.error.user", locale = locale, user = user).into_owned()
        }
        Some(Lack::Other) => {
            let reason = match outcome {
                Outcome::Exited { stderr, .. } => client::reason(stderr),
                _ => client::refusal(outcome, locale).unwrap_or_default(),
            };
            t!(
                "docker.error.exec",
                locale = locale,
                name = name,
                reason = reason
            )
            .into_owned()
        }
    }))
}

enum Unready {
    Probes(Vec<Probe>),
    Failed(String),
}

/// Where a program starts in a container. The directory of the target is that of the project
/// itself, and what is below follows the pairs of paths. Empty is the container's own directory.
fn directory(request: &CommandRequest) -> Result<String, String> {
    let target = &request.target;
    let own = target.setting(DIRECTORY);
    let path = match &request.directory {
        Directory::Any => return Ok(String::new()),
        Directory::Absolute(path) => return Ok(path.clone()),
        Directory::Project(path) => paths::plain(path),
    };
    if mode(target) == Mode::New {
        return Ok(paths::join(own, path));
    }
    if path == "." && !own.is_empty() {
        return Ok(own.to_owned());
    }
    if let Some(mapped) = paths::map(&request.paths, path) {
        return Ok(mapped);
    }
    match (path, own) {
        (".", _) => Ok(String::new()),
        (_, "") => {
            let locale = &target.locale;
            Err(t!("docker.error.unmapped", locale = locale, path = path).into_owned())
        }
        (path, own) => Ok(paths::join(own, path)),
    }
}

/// One field of the value of `--mount`, which is a line of CSV.
fn csv(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

/// The options that a run and what the editor shows have in common, before the variables.
fn options(target: &Target, directory: &str) -> Vec<String> {
    let mut options = Vec::new();
    let mut option = |name: &str, value: &str| {
        if !value.is_empty() {
            options.extend([name.to_owned(), value.to_owned()]);
        }
    };
    if mode(target) == Mode::New {
        // Not `-v`: it makes an empty directory when there is no project in that place.
        if let Some(root) = target
            .place
            .root
            .as_deref()
            .filter(|_| !client::is_remote(target))
        {
            let source = csv(&format!("source={root}"));
            let to = csv(&format!("target={}", target.setting(DIRECTORY)));
            option("--mount", &format!("type=bind,{source},{to}"));
        }
        option("--network", target.setting(NETWORK));
    }
    option("-u", target.setting(USER));
    option("-w", directory);
    options
}

/// What the exit codes that Docker shares with programs mean.
fn exits(request: &CommandRequest) -> Vec<Exit> {
    let locale = &request.target.locale;
    let program = &request.program[..request.program.floor_char_boundary(200)];
    let mut exits = vec![
        (
            126,
            t!("docker.exit.not_run", locale = locale, program = program),
        ),
        (
            127,
            t!("docker.exit.not_found", locale = locale, program = program),
        ),
    ];
    if mode(&request.target) == Mode::New {
        exits.push((125, t!("docker.exit.engine", locale = locale)));
    }
    let exit = |(code, message): (i32, std::borrow::Cow<'_, str>)| Exit {
        code,
        message: message.into_owned(),
    };
    exits.into_iter().map(exit).collect()
}

fn launch(request: &CommandRequest, directory: &str) -> Launch {
    let target = &request.target;
    let (run, new) = (&request.run, mode(target) == Mode::New);
    let options = options(target, directory);
    let name = format!("neruvik-{run}");
    let remove = target.setting(REMOVE) != "false";
    let mut start = vec![if new { "run" } else { "exec" }];
    if new {
        start.extend(remove.then_some("--rm"));
        start.push("--init");
    }
    let end = [
        target.setting(if new { IMAGE } else { CONTAINER }),
        &request.program,
    ];
    let command = docker(target)
        .args(start.iter().copied())
        .args(options.clone());
    let command = if new {
        command.args(["--name", &name])
    } else {
        command.args(process::mark(run))
    };
    let command = variables::pass(command, &request.variables)
        .args(end)
        .args(request.args.iter().cloned());
    let display = client::shown(target)
        .into_iter()
        .chain(start.into_iter().map(str::to_owned))
        .chain(options)
        .chain(variables::shown(&request.variables))
        .chain(end.map(str::to_owned))
        .chain(request.args.iter().cloned())
        .collect();
    let (stop, cleanup) = if new {
        // The engine can still make the container for a client that is gone. No command waits for
        // that, but this one ends by itself after two seconds. A container that is kept is never
        // removed here, also when it could not be stopped.
        let filter = format!("container={name}");
        let wait = docker(target).args(["events", "--until", "-2s", "--filter", &filter]);
        let removal = docker(target).args(["rm", "-f", "-v", &name]);
        let stop = docker(target).args(["stop", "-t", GRACE, &name]);
        (
            stop,
            if remove {
                vec![wait, removal]
            } else {
                Vec::new()
            },
        )
    } else {
        let cleanup = process::cleanup(exec(target), run);
        (process::stop(exec(target), run), vec![cleanup])
    };
    Launch {
        command,
        display,
        stop: vec![stop],
        cleanup,
        exits: exits(request),
    }
}

impl Provider for Docker {
    fn kinds(&self, locale: &str) -> Vec<Kind> {
        vec![Kind {
            id: KIND.into(),
            name: "Docker".into(),
            description: t!("docker.description", locale = locale).into_owned(),
            badge: "D".into(),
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
        match verify(target, target.setting(DIRECTORY)) {
            Ok(detail) => Check::Ok { detail },
            Err(Unready::Probes(probes)) => Check::Probes { probes },
            Err(Unready::Failed(message)) => Check::Failed {
                message,
                offer: None,
            },
        }
    }

    fn command(&self, request: &CommandRequest) -> CommandReply {
        let directory = match directory(request) {
            Ok(directory) => directory,
            Err(message) => return CommandReply::Failed { message },
        };
        match verify(&request.target, &directory) {
            Ok(_) => CommandReply::Launch(launch(request, &directory)),
            Err(Unready::Probes(probes)) => CommandReply::Probes { probes },
            Err(Unready::Failed(message)) => CommandReply::Failed { message },
        }
    }
}

#[cfg(test)]
mod tests;
