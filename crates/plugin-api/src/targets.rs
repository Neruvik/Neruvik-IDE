//! Run targets: places other than this computer where a plugin can run a program.
//!
//! A plugin with this capability never starts anything. It describes settings and answers with
//! commands; Neruvik runs them, owns their output, their deadline and their end. Every call is
//! stateless and carries the kind, the settings and the results of the probes so far.

use crate::ui::{Control, ControlKind, Input, View, valid_id};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Capability advertised by plugins that provide kinds of run targets.
pub const CAPABILITY: &str = "neruvik.run-targets.v1";
/// Lists the kinds of targets.
pub const KINDS: &str = "targets/kinds";
/// Describes the settings of a target.
pub const FORM: &str = "targets/form";
/// Checks whether a target can be used.
pub const CHECK: &str = "targets/check";
/// Tells what a target is for another one that runs through it.
pub const PLACE: &str = "targets/place";
/// Turns a program into the command that runs it in a target.
pub const COMMAND: &str = "targets/command";

/// How many probes one reply may ask for.
pub const MAX_PROBES: usize = 16;
/// How many bytes of each output stream of a probe a plugin gets.
pub const MAX_OUTPUT: usize = 256 * 1024;

const MAX_KINDS: usize = 32;
const MAX_FIELDS: usize = 256;
const MAX_ARGUMENTS: usize = 4096;
const MAX_COMMAND_BYTES: usize = 1024 * 1024;
const MAX_STOPS: usize = 8;
const MAX_EXITS: usize = 16;
const MAX_PATHS: usize = 64;
const MAX_TEXT: usize = 4096;
const MAX_NAME: usize = 256;

/// A kind of target.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Kind {
    /// Stable identifier, unique within the plugin.
    pub id: String,
    pub name: String,
    /// The name for a list with little room, where more is said beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    pub description: String,
    /// One or two letters drawn as the icon.
    pub badge: String,
    /// Why this kind cannot be used on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// The setting with the ID of the target to run through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_field: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct KindsRequest {
    pub locale: String,
    /// The system of this computer, for a kind that only some systems have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Kinds {
    pub kinds: Vec<Kind>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

/// Where the commands of the plugin will run: this computer, or the target it runs through.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Place {
    /// The directory of the project as seen there. Absent when nothing maps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Absent when Neruvik does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// The name of the target it is, for texts. Absent for this computer. Neruvik sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where it is, as the end of a phrase: "on another computer". Absent for this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

impl Place {
    /// Whether every path is absolute and short, as are the texts.
    pub fn is_valid(&self) -> bool {
        let paths = [&self.root, &self.home].into_iter().flatten();
        let texts = [&self.name, &self.at].into_iter().flatten();
        paths.clone().all(|path| {
            let drive = path.as_bytes().get(1) == Some(&b':');
            (path.starts_with(['/', '\\']) || drive)
                && !path.contains('\0')
                && short(path, MAX_TEXT)
        }) && texts.clone().all(|text| short(text, MAX_NAME))
    }
}

/// What every call about a target carries.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Target {
    pub kind: String,
    /// Values by field. Secrets are left out.
    pub settings: BTreeMap<String, String>,
    /// The secret fields that have a value.
    #[serde(default)]
    pub secrets: BTreeSet<String>,
    pub place: Place,
    #[serde(default)]
    pub results: Vec<ProbeResult>,
    pub locale: String,
}

impl Target {
    /// The value of a setting, or an empty text.
    pub fn setting(&self, field: &str) -> &str {
        self.settings.get(field).map_or("", String::as_str)
    }

    /// The outcome of a probe, once Neruvik has run it.
    pub fn result(&self, probe: &str) -> Option<&Outcome> {
        self.results
            .iter()
            .find(|result| result.id == probe)
            .map(|result| &result.outcome)
    }
}

/// A command for Neruvik to run in the [`Place`] of the target.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Command {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// An absolute directory in that place. Without one, the command does not depend on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(default)]
    pub variables: BTreeMap<String, Value>,
    /// What the program reads from its standard input, which ends after it. Unlike arguments, no
    /// other program can read it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input: String,
    /// The program can write UTF-16LE, as some programs of Windows do. A stream of its output
    /// that starts with the mark of UTF-16LE, or has a line end of it, is read as such, the
    /// others as UTF-8 like always.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub utf16: bool,
}

/// The value of an environment variable.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    Text(String),
    /// The secret kept for this field. Neruvik puts it into the environment of the process.
    Secret(String),
}

impl Command {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    #[must_use]
    pub fn args<T: Into<String>>(mut self, args: impl IntoIterator<Item = T>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn variable(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.variables
            .insert(name.into(), Value::Text(value.into()));
        self
    }

    #[must_use]
    pub fn secret(mut self, name: impl Into<String>, field: impl Into<String>) -> Self {
        self.variables
            .insert(name.into(), Value::Secret(field.into()));
        self
    }

    #[must_use]
    pub fn input(mut self, text: impl Into<String>) -> Self {
        self.input = text.into();
        self
    }

    /// Checks the size of the command and the names of its variables.
    pub fn is_valid(&self) -> bool {
        let values = self.variables.iter().map(|(name, value)| match value {
            Value::Text(text) => name.len() + text.len(),
            Value::Secret(field) => name.len() + field.len(),
        });
        let bytes = self.args.iter().map(String::len).sum::<usize>()
            + values.sum::<usize>()
            + self.input.len();
        let directory = self.directory.as_deref().unwrap_or_default();
        !self.program.trim().is_empty()
            && self.program.len() <= MAX_TEXT
            && directory.len() <= MAX_TEXT
            && self.args.len() <= MAX_ARGUMENTS
            && self.variables.len() <= MAX_ARGUMENTS
            && bytes <= MAX_COMMAND_BYTES
            && ![self.program.as_str(), directory]
                .into_iter()
                .chain(self.args.iter().map(String::as_str))
                .any(|text| text.contains('\0'))
            && self.variables.iter().all(|(name, value)| {
                valid_variable(name)
                    && match value {
                        Value::Text(text) => !text.contains('\0'),
                        Value::Secret(field) => valid_id(field),
                    }
            })
    }
}

fn valid_variable(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0'])
}

/// A command whose result the plugin needs to answer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Probe {
    /// Unique for the command: the same ID with another command is another probe.
    pub id: String,
    pub command: Command,
    /// Bounded by Neruvik.
    pub timeout_ms: u64,
    /// It changes something, such as starting a service. Neruvik runs it once, and only after an
    /// explicit action of the person or in a run.
    #[serde(default)]
    pub effect: bool,
    /// Keep the end of an output that is longer than [`MAX_OUTPUT`], and not its beginning.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tail: bool,
}

impl Probe {
    /// A probe that only reads, with a deadline of ten seconds.
    pub fn new(id: impl Into<String>, command: Command) -> Self {
        Self {
            id: id.into(),
            command,
            timeout_ms: 10_000,
            effect: false,
            tail: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProbeResult {
    pub id: String,
    pub outcome: Outcome,
}

/// How a probe ended.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Exited {
        /// Absent when a signal ended the program.
        code: Option<i32>,
        /// At most [`MAX_OUTPUT`] bytes of each stream.
        stdout: String,
        stderr: String,
    },
    /// The program is not installed there.
    NotFound,
    TimedOut,
    Failed {
        message: String,
    },
}

impl Outcome {
    /// The output of a program that ended with code 0.
    pub fn output(&self) -> Option<&str> {
        match self {
            Self::Exited {
                code: Some(0),
                stdout,
                ..
            } => Some(stdout),
            _ => None,
        }
    }
}

/// Where the value of a field is kept.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Store {
    /// The project's `.neruvik/config.json`.
    #[default]
    Project,
    /// The preferences of this computer.
    Computer,
    /// The credential store of the system.
    Secret,
}

/// A pair of the same directory in the project and in the target.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct PathPair {
    /// Relative to the project, with `/`; `.` is the project itself.
    pub project: String,
    /// Absolute in the target.
    pub target: String,
    /// Where the plugin found the pair, such as "from a mount". Empty when the person wrote it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FormRequest {
    #[serde(flatten)]
    pub target: Target,
    /// The field that the person changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<String>,
    /// The button that the person clicked, or the offer of a failed check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

/// The settings of a target. With probes it is not final: Neruvik shows it and asks again.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Form {
    /// The controls. Their initial values are the values of the fields.
    pub view: Option<View>,
    /// Fields that are not kept in the project. A [`crate::ui::Input::Secret`] never is, also when
    /// it is left out here.
    #[serde(default)]
    pub stores: BTreeMap<String, Store>,
    #[serde(default)]
    pub summary: Summary,
    /// Pairs of directories that the plugin found.
    #[serde(default)]
    pub paths: Vec<PathPair>,
    #[serde(default)]
    pub probes: Vec<Probe>,
}

/// How the shared parts of the editor describe a target.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Summary {
    /// Below the name, such as "Running container on this computer".
    pub title: String,
    /// After the kind in the list, such as "new container".
    #[serde(default)]
    pub variant: String,
    /// In the step of the target, such as "container".
    #[serde(default)]
    pub step: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CheckRequest {
    #[serde(flatten)]
    pub target: Target,
    /// The person asked for the check. Without it the editor checks by itself, when it shows the
    /// target: a plugin then does not start or change anything, and may say what it did not check.
    /// Only a check that was asked for may have probes with an effect.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Check {
    Probes {
        probes: Vec<Probe>,
    },
    Ok {
        #[serde(default)]
        detail: String,
    },
    Failed {
        message: String,
        /// A form action that can repair it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offer: Option<Offer>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Offer {
    pub action: String,
    pub label: String,
}

/// Asks a target what it is for another one that runs through it.
#[derive(Debug, Deserialize, Serialize)]
pub struct PlaceRequest {
    #[serde(flatten)]
    pub target: Target,
    pub paths: Vec<PathPair>,
    /// A run or a check that the person asked for needs the answer: probes may change something.
    /// Without it nothing is started, and an answer can be the best guess.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlaceReply {
    Probes {
        probes: Vec<Probe>,
    },
    /// The place inside the target. Its `root` is where [`COMMAND`] would start a program for
    /// the project's directory, and absent when nothing maps it.
    Known(Place),
    Failed {
        message: String,
    },
}

/// Where a program starts in the target.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Directory {
    /// Relative to the project, with `/`; `.` is the project itself.
    Project(String),
    /// Absolute in the target.
    Absolute(String),
    /// The command of another target that does not depend on it.
    Any,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommandRequest {
    #[serde(flatten)]
    pub target: Target,
    /// Letters and digits that mark the process, so that the stop commands find it.
    pub run: String,
    pub program: String,
    pub args: Vec<String>,
    pub directory: Directory,
    pub variables: BTreeMap<String, String>,
    pub paths: Vec<PathPair>,
    /// The command is only shown in the editor. A probe that changes something is refused then:
    /// answer with what a run would start, as if it were there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
    /// The person asked for what the command is for: a run, a check or a button. Without it the
    /// command, also one that runs, only helps to show something, such as the choices of a target
    /// that runs through this one. Then it must start nothing and contact no address that the
    /// project's files name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CommandReply {
    Probes { probes: Vec<Probe> },
    Launch(Launch),
    Failed { message: String },
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Launch {
    pub command: Command,
    /// The program and arguments that the editor shows. It leaves out only what makes stopping
    /// possible.
    pub display: Vec<String>,
    /// Commands that end the process, run in order before its local client is ended.
    #[serde(default)]
    pub stop: Vec<Command>,
    /// Commands for when a stop command failed, for example because the program was just starting.
    /// They run once the client has ended and can start nothing more. When they succeed, nothing
    /// of the program is left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleanup: Vec<Command>,
    /// What exit codes of the command mean, shown after its output.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<Exit>,
}

/// What an exit code means when it can come from the target and not from the program.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Exit {
    pub code: i32,
    pub message: String,
    /// Only when the end of the standard error has this text: a client can share the code with
    /// the programs that it runs. Then the client failed and not the program, and the message is
    /// the result of the run. Empty for every end with the code.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stderr: String,
    /// No program can end with this code: only the client of the target does. The client failed
    /// then, and the message is the result of the run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub client: bool,
}

fn short(text: &str, limit: usize) -> bool {
    text.len() <= limit
}

impl Kinds {
    /// Checks the number of kinds, their identifiers and the size of their texts.
    pub fn is_valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        self.kinds.len() <= MAX_KINDS
            && self.kinds.iter().all(|kind| {
                valid_id(&kind.id)
                    && ids.insert(&kind.id)
                    && !kind.name.trim().is_empty()
                    && short(&kind.name, MAX_NAME)
                    && kind
                        .short_name
                        .as_ref()
                        .is_none_or(|name| !name.trim().is_empty() && short(name, MAX_NAME))
                    && short(&kind.description, MAX_TEXT)
                    && (1..=2).contains(&kind.badge.chars().count())
                    && kind
                        .unavailable
                        .as_ref()
                        .is_none_or(|text| short(text, MAX_NAME))
                    && kind.through_field.as_deref().is_none_or(valid_id)
            })
    }
}

/// Checks the probes of one reply: their number, identifiers and commands.
pub fn valid_probes(probes: &[Probe]) -> bool {
    let mut ids = BTreeSet::new();
    probes.len() <= MAX_PROBES
        && probes
            .iter()
            .all(|probe| valid_id(&probe.id) && ids.insert(&probe.id) && probe.command.is_valid())
}

/// Checks pairs of paths. The one in the project must stay inside it.
pub fn valid_paths(paths: &[PathPair]) -> bool {
    paths.len() <= MAX_PATHS
        && paths.iter().all(|pair| {
            short(&pair.project, MAX_TEXT)
                && short(&pair.target, MAX_TEXT)
                && short(&pair.origin, MAX_NAME)
                && !pair.target.is_empty()
                && valid_project_path(&pair.project)
        })
}

/// Whether a path with `/` is relative and does not leave the project.
pub fn valid_project_path(path: &str) -> bool {
    !path.starts_with('/')
        && !path.contains(['\\', '\0'])
        && path.split('/').all(|part| part != "..")
        && path.as_bytes().get(1) != Some(&b':')
}

impl Form {
    /// Where the value of a field is kept.
    pub fn store(&self, field: &str) -> Store {
        let secret = |control: &Control| control.id == field && control.is_secret();
        if self.view.iter().flat_map(View::controls).any(secret) {
            return Store::Secret;
        }
        self.stores.get(field).copied().unwrap_or_default()
    }

    /// Whether a form can have the control, and its store fits it.
    fn keeps(&self, control: &Control) -> bool {
        let store = self.stores.get(&control.id).copied();
        match &control.kind {
            ControlKind::Region { .. } | ControlKind::Tabs { .. } => false,
            ControlKind::Field(field) if matches!(field.input, Input::Secret { .. }) => {
                store.is_none_or(|store| store == Store::Secret)
            }
            // Only a secret input hides what is typed.
            ControlKind::Field(_) => store != Some(Store::Secret),
            _ => true,
        }
    }

    /// Checks the view, the fields it names, and what comes with it.
    pub fn is_valid(&self) -> bool {
        let view = self.view.as_ref().is_some_and(|view| {
            view.is_valid()
                && view.outputs.is_empty()
                && view.controls().all(|control| self.keeps(control))
                && view
                    .set
                    .keys()
                    .all(|field| self.store(field) != Store::Secret)
        });
        view && self.stores.len() <= MAX_FIELDS
            && self.stores.keys().all(|field| valid_id(field))
            && short(&self.summary.title, MAX_NAME)
            && short(&self.summary.variant, MAX_NAME)
            && short(&self.summary.step, MAX_NAME)
            && valid_paths(&self.paths)
            && valid_probes(&self.probes)
    }
}

impl Check {
    /// Checks the probes and the size of the texts.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Probes { probes } => !probes.is_empty() && valid_probes(probes),
            Self::Ok { detail } => short(detail, MAX_TEXT),
            Self::Failed { message, offer } => {
                valid_message(message)
                    && offer.as_ref().is_none_or(|offer| {
                        valid_id(&offer.action)
                            && !offer.label.is_empty()
                            && short(&offer.label, MAX_NAME)
                    })
            }
        }
    }
}

impl Exit {
    /// Whether it explains a command that ended with this code, after this text on its standard
    /// error.
    pub fn explains(&self, code: Option<i32>, stderr: &str) -> bool {
        code == Some(self.code) && stderr.contains(&self.stderr)
    }

    fn is_valid(&self) -> bool {
        valid_message(&self.message) && short(&self.stderr, MAX_NAME)
    }
}

impl PlaceReply {
    /// Checks the probes, or the paths and texts.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Probes { probes } => !probes.is_empty() && valid_probes(probes),
            Self::Known(place) => place.is_valid(),
            Self::Failed { message } => valid_message(message),
        }
    }
}

impl CommandReply {
    /// Checks the probes or the commands.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Probes { probes } => !probes.is_empty() && valid_probes(probes),
            Self::Launch(launch) => {
                launch.command.is_valid()
                    && !launch.display.is_empty()
                    && Command::new("display").args(&launch.display).is_valid()
                    && launch.stop.len() <= MAX_STOPS
                    && launch.stop.iter().all(Command::is_valid)
                    && launch.cleanup.len() <= MAX_STOPS
                    && launch.cleanup.iter().all(Command::is_valid)
                    && launch.exits.len() <= MAX_EXITS
                    && launch.exits.iter().all(Exit::is_valid)
            }
            Self::Failed { message } => valid_message(message),
        }
    }
}

fn valid_message(message: &str) -> bool {
    !message.trim().is_empty() && short(message, MAX_TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn launch(command: Command) -> CommandReply {
        CommandReply::Launch(Launch {
            command,
            display: vec!["docker".into()],
            ..Launch::default()
        })
    }

    #[test]
    fn commands_have_the_documented_form() {
        let command = Command::new("docker")
            .args(["exec", "app"])
            .variable("NAME", "value")
            .secret("TOKEN", "token");
        let text = json!({
            "program": "docker",
            "args": ["exec", "app"],
            "variables": {"NAME": {"text": "value"}, "TOKEN": {"secret": "token"}},
        });
        assert_eq!(serde_json::to_value(&command).unwrap(), text);
        let reply = serde_json::to_value(launch(command)).unwrap();
        assert_eq!(reply["status"], "launch");
        assert!(
            serde_json::from_value::<CommandReply>(reply)
                .unwrap()
                .is_valid()
        );
        let directory = serde_json::to_value(Directory::Project("src".into())).unwrap();
        assert_eq!(directory, json!({"project": "src"}));
    }

    #[test]
    fn a_request_is_flat() {
        let request = FormRequest {
            target: Target {
                kind: "container".into(),
                ..Target::default()
            },
            changed: Some("context".into()),
            action: None,
        };
        let value = serde_json::to_value(request).unwrap();
        assert_eq!(
            (&value["kind"], &value["changed"]),
            (&json!("container"), &json!("context"))
        );
    }

    #[test]
    fn replies_out_of_bounds_are_refused() {
        assert!(launch(Command::new("docker")).is_valid());
        for command in [
            Command::new(" "),
            Command::new("a").arg("b\0c"),
            Command::new("a").variable("A=B", ""),
            Command::new("a").secret("A", "not a field"),
            Command::new("a").arg("x".repeat(MAX_COMMAND_BYTES + 1)),
        ] {
            assert!(!launch(command).is_valid());
        }
        let probe = Probe::new("list", Command::new("docker"));
        assert!(valid_probes(std::slice::from_ref(&probe)));
        assert!(!valid_probes(&[probe.clone(), probe]));
        assert!(!Check::Probes { probes: vec![] }.is_valid());
        assert!(!Form::default().is_valid(), "a form has a view");
    }

    #[test]
    fn what_a_launch_can_leave_out_is_left_out() {
        let old = json!({"status": "launch", "command": {"program": "a"}, "display": ["a"]});
        let CommandReply::Launch(mut launch) = serde_json::from_value(old).unwrap() else {
            panic!("a launch");
        };
        assert!(launch.stop.is_empty() && launch.cleanup.is_empty() && launch.exits.is_empty());
        let value = serde_json::to_value(&launch).unwrap();
        assert!(value.get("cleanup").is_none() && value.get("exits").is_none());
        launch.exits.push(Exit {
            code: 127,
            message: "Not found".into(),
            stderr: String::new(),
            client: false,
        });
        launch.cleanup.push(Command::new("docker"));
        let reply = serde_json::to_value(CommandReply::Launch(launch.clone())).unwrap();
        assert_eq!(
            reply["exits"],
            json!([{"code": 127, "message": "Not found"}])
        );
        let read = serde_json::from_value::<CommandReply>(reply).unwrap();
        assert!(read.is_valid());
        launch.exits[0].message.clear();
        assert!(!CommandReply::Launch(launch).is_valid());
    }

    #[test]
    fn a_command_can_have_input_and_an_exit_code_a_condition() {
        let command = Command::new("ssh").input("export A='b'\n");
        let value = serde_json::to_value(&command).unwrap();
        assert_eq!(value["input"], "export A='b'\n");
        assert!(launch(command).is_valid());
        assert!(!launch(Command::new("ssh").input("x".repeat(MAX_COMMAND_BYTES + 1))).is_valid());
        let exit = json!({"code": 255, "message": "Lost", "stderr": "closed by remote host"});
        let exit: Exit = serde_json::from_value(exit).unwrap();
        assert!(exit.explains(Some(255), "Connection to a closed by remote host.\r\n"));
        assert!(!exit.explains(Some(255), "PHP Fatal error"));
        assert!(!exit.explains(Some(1), "closed by remote host"));
        assert!(!exit.explains(None, "closed by remote host"));
    }

    #[test]
    fn a_secret_field_is_never_kept_anywhere_else() {
        let form = |input: &str, stores: serde_json::Value| {
            let control =
                json!({"id": "a", "kind": "field", "label": "A", "input": {"type": input}});
            let section = json!({"id": "row", "title": "", "controls": [control]});
            let view = json!({"id": "form", "revision": 1, "sections": [section]});
            serde_json::from_value::<Form>(json!({"view": view, "stores": stores})).unwrap()
        };
        let secret = form("secret", json!({}));
        assert!(secret.is_valid());
        assert_eq!(secret.store("a"), Store::Secret);
        assert!(!form("secret", json!({"a": "project"})).is_valid());
        assert!(!form("text", json!({"a": "secret"})).is_valid());
        assert_eq!(
            form("text", json!({"a": "computer"})).store("a"),
            Store::Computer
        );
    }

    #[test]
    fn a_place_has_absolute_paths_and_leaves_out_what_is_not_known() {
        let known = |root: &str| {
            PlaceReply::Known(Place {
                root: Some(root.into()),
                os: Some(Os::Linux),
                ..Place::default()
            })
        };
        let value = serde_json::to_value(known("/srv/app")).unwrap();
        assert_eq!(
            value,
            json!({"status": "known", "root": "/srv/app", "os": "linux"})
        );
        let read = serde_json::from_value::<PlaceReply>(value).unwrap();
        assert!(read.is_valid() && known("C:\\x").is_valid());
        assert!(!known("app").is_valid() && !known("").is_valid());
        assert!(!PlaceReply::Probes { probes: vec![] }.is_valid());
    }

    #[test]
    fn paths_stay_in_the_project() {
        for (path, valid) in [
            (".", true),
            ("src/web", true),
            ("../other", false),
            ("a/../../b", false),
            ("/etc", false),
            ("C:/x", false),
        ] {
            assert_eq!(valid_project_path(path), valid, "{path}");
        }
    }
}
