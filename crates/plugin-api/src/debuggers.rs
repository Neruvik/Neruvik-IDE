//! Debuggers: what a plugin knows about debugging the programs of a language.
//!
//! As with [`targets`](crate::targets), a plugin with this capability never starts anything. It
//! says which files it is for, and answers with the command of an adapter that speaks the Debug
//! Adapter Protocol; Neruvik runs it and talks to it. Every call is stateless and carries the
//! results of the probes so far.

pub mod setup;

use crate::targets::{Command, MAX_PROBES, Os, Outcome, Probe, ProbeResult, Value as Variable};
use crate::ui::valid_id;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Capability advertised by plugins that provide debuggers.
pub const CAPABILITY: &str = "neruvik.debuggers.v1";
/// Lists the debuggers.
pub const LIST: &str = "debuggers/list";
/// Tells how to start the program of a file under a debugger.
pub const START: &str = "debuggers/start";

/// Stands in the arguments of an adapter for a free port of this computer, where the adapter
/// listens in place of its standard input.
pub const PORT: &str = "${port}";

/// Stands in the texts of [`Listens`] for the key of the project.
pub const KEY: &str = "${key}";

const MAX_DEBUGGERS: usize = 32;
const MAX_ENDINGS: usize = 64;
const MAX_SETTINGS: usize = 32;
const MAX_TEXT: usize = 4096;
const MAX_NAME: usize = 256;
const MAX_LAUNCH_BYTES: usize = 256 * 1024;

/// A debugger of a plugin.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Debugger {
    /// Stable identifier, unique within the plugin.
    pub id: String,
    pub name: String,
    /// The endings of the files that it starts, in small letters and without a dot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The names of files that are at the top of the projects that it starts, such as
    /// `Cargo.toml`. It is for a project when no debugger is for the open file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// Which hits of a breakpoint can stop the program, besides those from a number on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<Hits>,
    /// One condition for a breakpoint that has a condition and a number of hits, for an adapter
    /// that would stop for either of them. `${condition}` stands for the condition, `${test}` for
    /// what has to be true of the number of hits, such as `== 3`, `>= 3` or `% 3 == 0`, and
    /// `${place}` for a text in double quotes that only this breakpoint has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<String>,
    /// The program can stop at exceptions: at all, at those that nobody catches, and at those of a
    /// class. Absent when a person cannot choose them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exceptions: Option<Exceptions>,
    /// A variable as the language writes it, for examples: `$total`. Without it, `total`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub variable: String,
    /// What the field for an expression says while it is empty. Neruvik has its own words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evaluate: String,
    /// Programs that somebody else starts can connect to the debugger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listens: Option<Listens>,
    /// Its page in the settings of a project. Absent when there is nothing to set or to check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<setup::Setup>,
}

/// A debugger that waits for programs, such as those of a web server. [`PORT`] and [`KEY`] in
/// its texts stand for the port and the key of the project.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Listens {
    /// The names of files at the top of the projects that can have such programs, besides those
    /// where a file of the debugger is open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// Where it waits, unless the project names another port.
    pub port: u16,
    /// What the panel says while nobody has connected, and what to do next.
    pub waiting: String,
    pub about: String,
    /// What a program needs to connect, as lines of its settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Setting>,
    /// Where they belong.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// A line of settings: `xdebug.mode = debug`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Setting {
    pub name: String,
    pub value: String,
}

/// What a person can choose about exceptions.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Exceptions {
    /// The name of a class, for the field where others are typed: `ValueError`.
    pub example: String,
    /// What else can stop the program, such as warnings: the label of the filter `errors` of the
    /// adapter.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub errors: String,
}

/// A way to count the hits of a breakpoint. A condition of the breakpoint is counted only when it
/// is true.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Hits {
    /// Only the one with this number: `== 3`.
    Exactly,
    /// Each of so many: `% 3`.
    Every,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ListRequest {
    pub locale: String,
    /// The system of this computer. Absent when Neruvik does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Debuggers {
    pub debuggers: Vec<Debugger>,
}

impl Debuggers {
    /// Checks the identifiers, the texts and how many there are.
    pub fn is_valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        let ending = |ending: &String| {
            let plain = |byte: u8| !byte.is_ascii_uppercase() && !b"./\\\0".contains(&byte);
            !ending.is_empty() && ending.len() <= MAX_NAME && ending.bytes().all(plain)
        };
        // In the directory itself, and not somewhere else.
        let name = |name: &String| {
            let plain = |byte: u8| !b"/\\:\0".contains(&byte);
            !matches!(&**name, "" | "." | "..") && name.len() <= MAX_NAME && name.bytes().all(plain)
        };
        self.debuggers.len() <= MAX_DEBUGGERS
            && self.debuggers.iter().all(|debugger| {
                valid_id(&debugger.id)
                    && ids.insert(&debugger.id)
                    && !debugger.name.trim().is_empty()
                    && debugger.name.len() <= MAX_NAME
                    && !(debugger.files.is_empty() && debugger.projects.is_empty())
                    && debugger.files.len().max(debugger.projects.len()) <= MAX_ENDINGS
                    && debugger.files.iter().all(ending)
                    && debugger.projects.iter().all(name)
                    && debugger.counted.as_ref().is_none_or(|counted| {
                        counted.len() <= MAX_TEXT && counted.contains("${condition}")
                    })
                    && debugger
                        .exceptions
                        .as_ref()
                        .is_none_or(|it| it.example.len().max(it.errors.len()) <= MAX_NAME)
                    && debugger.setup.as_ref().is_none_or(|setup| {
                        // It is no use to name a port where nobody waits.
                        let waits = debugger.listens.is_some();
                        let fits =
                            |it: &setup::Field| waits || it.kind == setup::FieldKind::Adapter;
                        setup.is_valid() && setup.fields.iter().all(fits)
                    })
                    && debugger.evaluate.len().max(debugger.variable.len()) <= MAX_NAME
                    && debugger.listens.as_ref().is_none_or(|listens| {
                        let texts = [&listens.waiting, &listens.about, &listens.note];
                        let settings = &listens.settings;
                        let short = |it: &Setting| it.name.len().max(it.value.len()) <= MAX_NAME;
                        listens.port != 0
                            && listens.projects.len() <= MAX_ENDINGS
                            && listens.projects.iter().all(name)
                            && !listens.waiting.trim().is_empty()
                            && texts.iter().all(|text| text.len() <= MAX_TEXT)
                            && settings.len() <= MAX_SETTINGS
                            && settings.iter().all(short)
                    })
            })
    }
}

/// A file or a project to debug.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StartRequest {
    /// The ID of the debugger.
    pub debugger: String,
    /// The absolute path of the open file. Empty when none is open, which only a debugger with
    /// `projects` can get.
    #[serde(default)]
    pub file: String,
    /// The absolute path of the project.
    pub root: String,
    /// The system of this computer. Absent when Neruvik does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    /// Wait at this port for programs that somebody else starts, in place of a start. Only for a
    /// debugger that [`listens`](Debugger::listens).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<u16>,
    /// The key of the project, which a program can have in its request. So it comes to the right
    /// one of the windows that wait. Only with `listen`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// An empty directory for what is built. Neruvik removes it after the session.
    pub scratch: String,
    /// The adapter and its arguments, when the project names one of its own. It takes the place of
    /// the one that the plugin would find.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adapter: Vec<String>,
    #[serde(default)]
    pub results: Vec<ProbeResult>,
    pub locale: String,
}

impl StartRequest {
    /// The outcome of a probe, once Neruvik has run it.
    pub fn result(&self, probe: &str) -> Option<&Outcome> {
        let result = self.results.iter().find(|result| result.id == probe);
        result.map(|result| &result.outcome)
    }
}

/// How an adapter reads what the protocol leaves open.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Dialect {
    pub count: Count,
    /// What is evaluated in the context `repl` is a command of the adapter.
    pub commands: bool,
    /// It starts the program as soon as it is told to. So that comes after the breakpoints.
    pub starts_at_once: bool,
}

/// How an adapter reads the `hitCondition` of a breakpoint.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Count {
    /// With a sign: `>= 3`.
    #[default]
    Signed,
    /// `3` stops at the third hit, and at those after it.
    From,
    /// `3` passes three hits, and stops at the fourth and at those after it.
    Passed,
}

/// How to start a program under a debugger.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Start {
    /// The plugin needs the results of these commands first.
    Probes { probes: Vec<Probe> },
    Launch {
        /// The adapter. It speaks by its standard input and output, or listens on a port when
        /// [`PORT`] is in its arguments.
        adapter: Command,
        /// What the adapter gets to start the program. With `"request": "attach"` it connects to
        /// one that runs.
        arguments: Map<String, Value>,
        /// Where the adapter is not like most of them.
        #[serde(default)]
        dialect: Dialect,
    },
    /// Why it cannot start, for the person: such as what to install.
    Failed { message: String },
}

impl Start {
    /// Checks the sizes. An adapter gets no secrets, since a debugger has no fields for them.
    pub fn is_valid(&self) -> bool {
        let plain = |command: &Command| {
            let mut values = command.variables.values();
            command.is_valid() && values.all(|value| matches!(value, Variable::Text(_)))
        };
        match self {
            Self::Probes { probes } => {
                let mut ids = BTreeSet::new();
                (1..=MAX_PROBES).contains(&probes.len())
                    && probes.iter().all(|probe| {
                        valid_id(&probe.id) && ids.insert(&probe.id) && plain(&probe.command)
                    })
            }
            Self::Launch {
                adapter, arguments, ..
            } => {
                let size = serde_json::to_string(arguments).map_or(usize::MAX, |text| text.len());
                plain(adapter) && size <= MAX_LAUNCH_BYTES
            }
            Self::Failed { message } => !message.trim().is_empty() && message.len() <= MAX_TEXT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(files: &[&str]) -> Debuggers {
        let files = files.iter().map(|file| (*file).to_owned()).collect();
        let debugger = Debugger {
            id: "go".into(),
            name: "Go".into(),
            files,
            hits: vec![Hits::Every],
            ..Debugger::default()
        };
        Debuggers {
            debuggers: vec![debugger],
        }
    }

    #[test]
    fn a_debugger_names_its_files_by_their_endings() {
        assert!(list(&["go", "blade-php"]).is_valid());
        for wrong in [&[][..], &[""], &[".go"], &["Go"], &["a/b"]] {
            assert!(!list(wrong).is_valid(), "{wrong:?}");
        }
        let mut project = list(&[]);
        for (name, valid) in [("Cargo.toml", true), ("..", false), ("a/b", false)] {
            project.debuggers[0].projects = vec![name.into()];
            assert_eq!(project.is_valid(), valid, "{name}");
        }
        let mut twice = list(&["go"]);
        twice.debuggers.extend(list(&["mod"]).debuggers);
        assert!(!twice.is_valid(), "the same ID");
        let mut counted = list(&["py"]);
        counted.debuggers[0].counted = Some("${condition} and ${test}".into());
        assert!(counted.is_valid());
        counted.debuggers[0].counted = Some("${test}".into());
        assert!(!counted.is_valid(), "the condition is lost");
    }

    #[test]
    fn a_reply_is_within_its_bounds() {
        let start = |value: Value| serde_json::from_value::<Start>(value).expect("a reply");
        let launch = json!({"status": "launch", "adapter": {"program": "dlv", "args": ["dap"]},
            "arguments": {"mode": "debug"}});
        assert!(start(launch.clone()).is_valid());
        let Start::Launch { dialect, .. } = start(launch.clone()) else {
            panic!("it starts")
        };
        assert_eq!(dialect, Dialect::default());
        let mut secret = launch;
        secret["adapter"]["variables"] = json!({"TOKEN": {"secret": "token"}});
        assert!(!start(secret).is_valid());
        assert!(!start(json!({"status": "probes", "probes": []})).is_valid());
        assert!(!start(json!({"status": "failed", "message": " "})).is_valid());
    }
}
