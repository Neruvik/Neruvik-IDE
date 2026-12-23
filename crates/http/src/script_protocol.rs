//! What the application and the script worker say to each other: one [`Job`] goes in, one
//! [`Report`] comes back. Both are plain data, so the worker needs no access to anything of
//! the application.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Prefix for one report written by the script worker.
pub const REPORT_MARKER: &str = "@@neruvik-http-script@@ ";

/// Which of the two scripts of a request runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// `< {% … %}`: before the request is built.
    #[default]
    Pre,
    /// `> {% … %}`: after the response arrived.
    Post,
}

/// What the script may use up, so that a bad script costs a bounded amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// How long it may compute, in milliseconds. Time spent in a delay does not count.
    pub time_ms: u64,
    /// The size of the engine's heap, in mebibytes.
    pub memory_mb: u64,
    /// The sum of all delays, in milliseconds.
    pub delay_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time_ms: 5_000,
            memory_mb: 64,
            delay_ms: 30_000,
        }
    }
}

/// The current pass of a `# @foreach` request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Iteration {
    pub variable: String,
    pub value: String,
    pub index: usize,
}

/// The response a handler looks at.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResponseData {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// What a server-sent event stream received, when the response was one.
    #[serde(default)]
    pub stream: Option<StreamData>,
}

/// The lines and the events of a stream that ended or was stopped, in the order they came.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StreamData {
    pub lines: Vec<String>,
    pub events: Vec<StreamEvent>,
}

/// One event of a stream.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StreamEvent {
    pub event: String,
    pub data: String,
    pub id: Option<String>,
}

/// One script to run.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Job {
    pub phase: Phase,
    /// The file the source came from, relative to the project with `/`: it is what the
    /// engine puts in error positions, and the place `import` paths start from.
    pub name: String,
    /// The code, padded so that its lines are the lines of that file.
    pub source: String,
    /// The files the code imports, by name, with everything they import in turn.
    pub modules: BTreeMap<String, String>,
    pub variables: BTreeMap<String, String>,
    /// `client.global` as it is now.
    pub globals: BTreeMap<String, String>,
    /// The values of the selected environment, for `$env`.
    pub environment: BTreeMap<String, String>,
    pub iteration: Option<Iteration>,
    pub response: Option<ResponseData>,
    pub limits: Limits,
}

/// The changes a script made to a set of variables.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    pub set: BTreeMap<String, String>,
    pub cleared: Vec<String>,
    /// `clearAll()` was called, before the other changes.
    pub cleared_all: bool,
}

impl Changes {
    /// Adds the changes of a script that ran after the ones already here.
    pub fn merge(&mut self, later: &Changes) {
        if later.cleared_all {
            self.set.clear();
            self.cleared.clear();
            self.cleared_all = true;
        }
        for name in &later.cleared {
            self.set.remove(name);
            if !self.cleared.contains(name) {
                self.cleared.push(name.clone());
            }
        }
        for (name, text) in &later.set {
            self.set.insert(name.clone(), text.clone());
            self.cleared.retain(|cleared| cleared != name);
        }
    }

    /// Applies the changes to `values`.
    pub fn apply(&self, values: &mut BTreeMap<String, String>) {
        if self.cleared_all {
            values.clear();
        }
        for name in &self.cleared {
            values.remove(name);
        }
        values.extend(self.set.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
}

/// What made the engine stop a script.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stop {
    /// It computed for longer than the time limit.
    Time,
    /// Its heap grew beyond the memory limit.
    Memory,
    /// Its delays added up to more than the limit.
    Delay,
    /// The worker did not answer, and was ended.
    Killed,
}

/// Why a script did not finish.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// `ReferenceError`, `SyntaxError`, …
    pub kind: String,
    pub message: String,
    /// Where it happened: the file, the line and the column, all counted from 1.
    pub file: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub stop: Option<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    Log,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Log {
    pub level: Level,
    pub text: String,
}

/// What a failed `client.assert` without a message of its own saw.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Assertion {
    /// A condition that was `false`.
    False,
    /// A value that is not `true`-like; the text is what it was.
    Missing(String),
}

/// One `client.test`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
    pub assertion: Option<Assertion>,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub elapsed_ms: u64,
}

/// What one script did.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub error: Option<Failure>,
    /// `request.variables`.
    pub variables: Changes,
    /// `client.global`.
    pub globals: Changes,
    pub logs: Vec<Log>,
    pub tests: Vec<TestResult>,
    pub elapsed_ms: u64,
}
