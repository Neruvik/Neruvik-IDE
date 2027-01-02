//! The test explorer: the project's tests as a list, run all, the failed ones or one, with
//! results in the list and as marks in the editor's gutter.
//!
//! [`runner`] has the kinds of tests. Each says how to list and run them and reads the output:
//! Rust (`cargo test`), Go (`go test`), Python (`pytest`) and PHP (`PHPUnit` and Codeception). [`session`] runs
//! the programs away from the thread that draws, on this computer or in a run target, and
//! [`explorer`] keeps the lists and [`actions`] does what the person asks for. [`follow`] reads the
//! tests of a run configuration while its output goes on to the Output panel.

mod actions;
mod cargo;
mod codeception;
mod composer;
mod explorer;
pub(crate) mod failure;
mod follow;
mod go;
mod junit;
#[cfg(test)]
mod live;
mod open;
mod pcre;
mod php;
mod php_command;
mod phpunit;
mod pytest;
mod run;
mod runner;
mod session;
mod teamcity;

pub(crate) use explorer::{Choice, Explorer, List, Place, gutter_marks};
pub(crate) use follow::plan;
pub(crate) use run::{Page, RunTests};
pub(crate) use runner::{Pick, Runner};

use std::time::Duration;

/// Whose results are meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// The runner that the Tests panel shows.
    Explorer,
    /// A run of a configuration.
    Run(crate::execution::RunId),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Unknown,
    Running,
    Passed,
    /// It passed, and the code it ran had warnings.
    Warned,
    /// It did not fail, but the runner does not trust it, for example one that checks nothing.
    Risky,
    Skipped,
    /// It says itself that it is not written yet.
    Incomplete,
    Failed,
    /// It ended with an error before it could check everything.
    Errored,
}

impl Status {
    pub(crate) fn is_failure(self) -> bool {
        matches!(self, Self::Failed | Self::Errored)
    }

    /// Its name for the person.
    pub(crate) fn name(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Unknown => t!("tests_panel.status.unknown"),
            Self::Running => t!("tests_panel.status.running"),
            Self::Passed => t!("tests_panel.status.passed"),
            Self::Warned => t!("tests_panel.status.warned"),
            Self::Risky => t!("tests_panel.status.risky"),
            Self::Skipped => t!("tests_panel.status.skipped"),
            Self::Incomplete => t!("tests_panel.status.incomplete"),
            Self::Failed => t!("tests_panel.status.failed"),
            Self::Errored => t!("tests_panel.status.errored"),
        }
    }

    pub(crate) fn is_pass(self) -> bool {
        matches!(self, Self::Passed | Self::Warned | Self::Risky)
    }

    pub(crate) fn is_skip(self) -> bool {
        matches!(self, Self::Skipped | Self::Incomplete)
    }

    /// The status of a test from those of its data sets.
    pub(crate) fn of_sets(sets: &[Set]) -> Self {
        // The first one that any set has decides. Sets that did not run leave the test open.
        [
            Self::Failed,
            Self::Errored,
            Self::Running,
            Self::Unknown,
            Self::Risky,
            Self::Warned,
            Self::Passed,
            Self::Incomplete,
        ]
        .into_iter()
        .find(|status| sets.iter().any(|set| set.status == *status))
        .unwrap_or(Self::Skipped)
    }
}

/// What the ID of a result names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    Test,
    /// A whole group, whose tests could not run.
    Group,
    /// A whole suite, which has ended: only its time is told.
    Suite,
}

/// What a runner told about a test.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Found {
    /// As in [`Case::id`].
    pub id: String,
    pub scope: Scope,
    pub set: Option<String>,
    pub status: Status,
    pub output: String,
    /// The file of the test, as the runner sees it.
    pub file: Option<String>,
    /// How to show it, when its ID does not tell.
    pub title: Option<Title>,
    /// How long it took, when the runner told.
    pub time: Option<Duration>,
}

/// The names under which a test is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Title {
    pub suite: String,
    /// The class, or the file of the tests.
    pub group: String,
    pub name: String,
}

impl Found {
    pub(crate) fn new(id: impl Into<String>, status: Status) -> Self {
        Self {
            id: id.into(),
            status,
            ..Self::default()
        }
    }
}

/// A test with one set of data from its provider.
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    /// `#0` or `"name"`, `[value]` of pytest, or the name of a subtest of Go.
    pub label: String,
    pub status: Status,
    pub output: String,
    pub time: Option<Duration>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Case {
    /// What the runner calls it: `module::name`, `file.py::name`, `package::TestName`,
    /// `App\CalcTest::testAdd`.
    pub id: String,
    pub status: Status,
    /// What the runner told about it, such as why it failed.
    pub output: String,
    pub sets: Vec<Set>,
    /// Its file, as the runner sees it, when the runner told it.
    pub file: Option<String>,
    /// Set by a runner that has suites.
    pub title: Option<Title>,
    pub time: Option<Duration>,
}

impl Case {
    /// The suite that it is in, for a runner that has suites.
    pub(crate) fn suite(&self) -> Option<&str> {
        self.title.as_ref().map(|title| title.suite.as_str())
    }

    /// The function's name, the last part of the id.
    pub fn name(&self) -> &str {
        match &self.title {
            Some(title) => &title.name,
            None => self.id.rsplit("::").next().unwrap_or(&self.id),
        }
    }

    /// The module, file, package or class, the rest of the id.
    pub fn group(&self) -> &str {
        match &self.title {
            Some(title) => &title.group,
            None => self.id.rsplit_once("::").map_or("", |(group, _)| group),
        }
    }
}

/// Listed tests by their names, each once.
fn sorted(mut ids: Vec<String>) -> Vec<Found> {
    ids.sort();
    ids.dedup();
    let found = ids.into_iter();
    found.map(|id| Found::new(id, Status::Unknown)).collect()
}

fn tail(text: &str, limit: usize) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(limit))..]
}

#[cfg(test)]
mod tests;
