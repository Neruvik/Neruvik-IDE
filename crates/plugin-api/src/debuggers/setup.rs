//! The page of a debugger in the settings of a project: what it needs, whether that is there, and
//! how to get it.
//!
//! The plugin describes the page and Neruvik draws it. The values belong to Neruvik, which keeps
//! them in the project. Nothing is changed before the person has seen what, and said yes.

use crate::targets::{Command, MAX_PROBES, Os, Outcome, Probe, ProbeResult, Value, valid_probes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Tells whether the debugger has what it needs. Only for one with a [`Setup`].
pub const SETUP: &str = "debuggers/setup";

const MAX_CHECKS: usize = 32;
const MAX_STEPS: usize = 8;
const MAX_NOTICES: usize = 4;
const MAX_TEXT: usize = 4096;
const MAX_NAME: usize = 256;

/// What the page has.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Setup {
    /// What is checked, such as `Xdebug`.
    pub name: String,
    /// The settings of the project that the debugger uses, each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    /// It can debug programs in run targets, so each of them can be checked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub targets: bool,
}

/// A setting of the project, which Neruvik keeps and uses itself.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Field {
    pub kind: FieldKind,
    /// Below its name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// In the field while it is empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub example: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// Where it waits for programs. Only for a debugger that listens.
    Port,
    /// What a program has in its request to come to this project.
    Key,
    /// The address of the page, with a button that opens it and waits for a program.
    Address,
    /// The command of the adapter, in place of the one that the plugin finds.
    Adapter,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SetupRequest {
    /// The ID of the debugger.
    pub debugger: String,
    /// The project as it is called where the probes run. Absent when it is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The system where the probes run. Absent when Neruvik does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
    /// The run target where the probes run. Absent for this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Inside>,
    /// The person asked for the check. Without it the page was only opened: then no probe may run
    /// a program that the project brings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// Where the debugger waits for programs. Only for one that listens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The key of the project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The adapter and its arguments, when the project names one of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adapter: Vec<String>,
    #[serde(default)]
    pub results: Vec<ProbeResult>,
    pub locale: String,
}

impl SetupRequest {
    /// The outcome of a probe, once Neruvik has run it.
    pub fn result(&self, probe: &str) -> Option<&Outcome> {
        let result = self.results.iter().find(|result| result.id == probe);
        result.map(|result| &result.outcome)
    }
}

/// A run target, as its plugin describes it.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Inside {
    pub name: String,
    /// The plugin of the target, and which of its kinds it is.
    pub plugin: String,
    pub kind: String,
    /// Its settings by field, without the secrets.
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

impl Inside {
    /// The value of a setting, or an empty text.
    pub fn setting(&self, field: &str) -> &str {
        self.settings.get(field).map_or("", String::as_str)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SetupReply {
    /// The plugin needs the results of these commands first. None of them may change anything.
    Probes {
        probes: Vec<Probe>,
    },
    Report(Box<Report>),
}

/// What was found.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Report {
    /// Without any, the person has to ask for the check.
    pub checks: Vec<Check>,
    /// What is missing at all, in two words. Without it, Neruvik counts what is wrong.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub missing: String,
    /// What the plugin can set right.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
    /// What the person has to do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Steps>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Check {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub level: Level,
    /// What it should be.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Right,
    /// It works, but something does not.
    Limited,
    Wrong,
}

/// A file with settings that the plugin can write.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Change {
    /// The question, such as "Set up Xdebug in app?".
    pub title: String,
    /// What happens to the file, or where the lines belong.
    pub about: String,
    /// The path of the file. Empty when the person chooses it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// All that is written to it.
    pub text: String,
    /// What to know before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
    /// Writes the file. Without it the person can only copy the text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write: Option<Command>,
    /// Has the server read the file, after it was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart: Option<Command>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Notice {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Steps {
    pub title: String,
    /// What they are for, such as the version of the language.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    pub steps: Vec<Step>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Step {
    pub text: String,
    /// Lines to copy.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// A line for the terminal of the project on this computer, which the person can run.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
}

fn named(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_NAME
}

/// The command gets no secrets: a debugger has no fields for them.
fn plain(command: &Command) -> bool {
    let mut values = command.variables.values();
    command.is_valid() && values.all(|value| matches!(value, Value::Text(_)))
}

impl Setup {
    pub fn is_valid(&self) -> bool {
        let mut kinds = BTreeSet::new();
        named(&self.name)
            && self.fields.iter().all(|field| {
                kinds.insert(field.kind)
                    && field.hint.len() <= MAX_TEXT
                    && field.example.len() <= MAX_NAME
            })
    }
}

impl SetupReply {
    /// Checks the sizes and the commands.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Probes { probes } => {
                (1..=MAX_PROBES).contains(&probes.len())
                    && valid_probes(probes)
                    && probes.iter().all(|it| !it.effect && plain(&it.command))
            }
            Self::Report(report) => report.is_valid(),
        }
    }
}

impl Report {
    fn is_valid(&self) -> bool {
        let check = |check: &Check| {
            named(&check.name) && check.value.len().max(check.note.len()) <= MAX_TEXT
        };
        self.checks.len() <= MAX_CHECKS
            && self.checks.iter().all(check)
            && self.missing.len() <= MAX_NAME
            && self.change.as_ref().is_none_or(Change::is_valid)
            && self.steps.as_ref().is_none_or(Steps::is_valid)
    }
}

impl Change {
    fn is_valid(&self) -> bool {
        let notice = |notice: &Notice| named(&notice.title) && notice.text.len() <= MAX_TEXT;
        named(&self.title)
            && !self.text.trim().is_empty()
            && self.text.len().max(self.about.len()).max(self.file.len()) <= MAX_TEXT
            && self.notices.len() <= MAX_NOTICES
            && self.notices.iter().all(notice)
            // The person sees which file is written.
            && (self.write.is_none() || !self.file.trim().is_empty())
            && (self.restart.is_none() || self.write.is_some())
            && self.write.iter().chain(&self.restart).all(plain)
    }
}

impl Steps {
    fn is_valid(&self) -> bool {
        let step = |step: &Step| {
            // A terminal would run what is before the end of a line.
            let one_line = !step.command.contains(char::is_control);
            named(&step.text) && one_line && step.code.len().max(step.command.len()) <= MAX_TEXT
        };
        named(&self.title)
            && self.about.len().max(self.note.len()) <= MAX_TEXT
            && (1..=MAX_STEPS).contains(&self.steps.len())
            && self.steps.iter().all(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid(reply: serde_json::Value) -> bool {
        let reply: SetupReply = serde_json::from_value(reply).expect("a reply");
        reply.is_valid()
    }

    #[test]
    fn a_page_has_each_field_once() {
        let field = |kind| Field {
            kind,
            hint: String::new(),
            example: String::new(),
        };
        let mut setup = Setup {
            name: "Xdebug".into(),
            fields: vec![field(FieldKind::Port), field(FieldKind::Key)],
            targets: true,
        };
        assert!(setup.is_valid());
        setup.fields.push(field(FieldKind::Port));
        assert!(!setup.is_valid());
    }

    #[test]
    fn nothing_changes_before_a_yes() {
        let probe = |effect: bool| {
            valid(json!({"status": "probes", "probes": [
                {"id": "php", "timeout_ms": 10, "effect": effect, "command": {"program": "php"}}]}))
        };
        assert!(probe(false));
        assert!(!probe(true), "a check only reads");
        let change =
            |change: serde_json::Value| valid(json!({"status": "report", "change": change}));
        let write = json!({"program": "tee"});
        assert!(change(json!({"title": "Set?", "text": "a = b"})));
        assert!(change(
            json!({"title": "Set?", "text": "a", "file": "/b", "write": write})
        ));
        assert!(
            !change(json!({"title": "Set?", "text": "a", "write": write})),
            "which file?"
        );
        assert!(!change(
            json!({"title": "Set?", "text": "a", "restart": write})
        ));
    }

    #[test]
    fn a_line_for_the_terminal_is_one_line() {
        let step = |command: &str| {
            let steps = json!({"title": "Install", "steps": [{"text": "Run", "command": command}]});
            valid(json!({"status": "report", "steps": steps}))
        };
        assert!(step("pecl install xdebug"));
        assert!(!step("pecl install xdebug\rrm -r ."));
    }
}
