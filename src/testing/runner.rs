//! The kinds of tests that the explorer knows. Each is a [`Kit`]; adding one means writing its
//! kit and naming it in [`Runner`].

use super::{Found, cargo, codeception, go, phpunit, pytest};
use crate::workspace::JobResult;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Runner {
    Cargo,
    Go,
    Pytest,
    Phpunit,
    Codeception,
}

/// In the order in which one is chosen for a project that has several.
const RUNNERS: [Runner; 5] = [
    Runner::Cargo,
    Runner::Go,
    Runner::Pytest,
    Runner::Phpunit,
    Runner::Codeception,
];

impl Runner {
    pub(crate) fn kit(self) -> &'static dyn Kit {
        match self {
            Self::Cargo => &cargo::Cargo,
            Self::Go => &go::Go,
            Self::Pytest => &pytest::Pytest,
            Self::Phpunit => &phpunit::Phpunit,
            Self::Codeception => &codeception::Codeception,
        }
    }

    /// The runners that a project has. It reads the disk.
    pub fn detect(root: &Path) -> Vec<Self> {
        let found = RUNNERS.iter().copied();
        found.filter(|runner| runner.kit().detect(root)).collect()
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        RUNNERS.into_iter().find(|runner| runner.name() == name)
    }

    /// The runners for the tests of a file.
    pub(crate) fn of_file(path: &Path) -> impl Iterator<Item = Self> {
        RUNNERS
            .into_iter()
            .filter(move |runner| runner.kit().owns(path))
    }

    pub fn name(self) -> &'static str {
        self.kit().name()
    }

    /// Whether its tests run in a run target. The others always run on this computer.
    pub(crate) fn travels(self) -> bool {
        self.kit().travels()
    }
}

/// The project whose tests are listed or run.
#[derive(Clone, Debug, Default)]
pub(crate) struct Project {
    pub root: PathBuf,
    /// The version of the runner, if its list told it.
    pub version: Option<(u32, u32)>,
    /// A directory outside of the project, where the tests run, for what must be somewhere.
    pub temporary: String,
}

/// A program of the project with its arguments. It starts in the directory of the project.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Call {
    pub program: String,
    pub args: Vec<String>,
}

impl Call {
    pub(crate) fn new<'a>(program: &str, args: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            program: program.to_owned(),
            args: args.into_iter().map(str::to_owned).collect(),
        }
    }
}

/// A test to run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pick {
    pub id: String,
    /// Only this data set of it.
    pub set: Option<String>,
    /// Its file, as the runner sees it.
    pub file: Option<String>,
    /// The ID is the name of a whole suite.
    pub suite: bool,
}

impl Pick {
    pub(crate) fn whole(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }
}

/// A test in the text of a file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spot {
    pub line: usize,
    pub name: String,
    /// What the runner calls it, when the file alone tells it.
    pub id: Option<String>,
    /// Only versions of the runner before this one take it for a test.
    pub before: Option<u32>,
}

/// Where text comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stream {
    Output,
    Errors,
}

/// What a program that has ended told.
#[derive(Debug, Default)]
pub(crate) struct Ending {
    /// Tests whose state was not told while it ran, or was told wrongly.
    pub found: Vec<Found>,
    /// What went wrong besides failed tests, for the person.
    pub problem: Option<String>,
    /// Told by a list: what it does not have. It holds until the next list.
    pub note: Option<String>,
    /// The end of what it wrote, without its report.
    pub said: String,
    pub version: Option<(u32, u32)>,
    /// It got to its end, so a test without a result does not exist any more.
    pub whole: bool,
}

/// Follows the output of one program. It works away from the thread that draws.
pub(crate) trait Reader: Send {
    /// Takes the next piece of output and gives the results in it.
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found>;
    fn end(self: Box<Self>, result: &JobResult) -> Ending;
}

/// What the explorer needs to know about a kind of tests.
pub(crate) trait Kit: Sync {
    fn name(&self) -> &'static str;
    fn detect(&self, root: &Path) -> bool;
    /// Of the files with its tests.
    fn extension(&self) -> &'static str;
    /// Whether this file can have tests of it.
    fn owns(&self, path: &Path) -> bool {
        path.extension()
            .is_some_and(|found| found == self.extension())
    }
    /// Whether what a target made of its command can be shown to a person.
    fn shows_command(&self) -> bool {
        true
    }
    /// Whether it can run in a run target.
    fn travels(&self) -> bool {
        false
    }
    /// The file name of its program, which run configurations have too.
    fn program(&self) -> &'static str {
        self.name()
    }
    /// Lists the tests without running them.
    fn list(&self, project: &Project) -> Call;
    fn list_reader(&self, project: &Project) -> Box<dyn Reader>;
    /// Runs these tests, or all without any. Several programs run one after another, whatever
    /// the results of the first ones.
    fn run(&self, project: &Project, picks: &[Pick]) -> Vec<Call>;
    fn run_reader(&self, project: &Project) -> Box<dyn Reader>;
    /// The command line, for the agent and the person.
    fn line(&self, project: &Project, picks: &[Pick]) -> String;
    /// The tests in the text of a file.
    fn spots(&self, path: &Path, text: &str) -> Vec<Spot>;
    /// Whether it tells its version and what became of every test. Then a list comes before the
    /// first run, and tests without results are told also when the program ended well.
    fn is_exact(&self) -> bool {
        false
    }
}

/// More output than this is not kept for a runner that is read at its end.
const MOST: usize = 64 * 1024 * 1024;

/// For runners whose whole output is read when they have ended.
pub(crate) struct Whole {
    text: String,
    parse: fn(&str) -> Vec<Found>,
}

impl Whole {
    pub(crate) fn boxed(parse: fn(&str) -> Vec<Found>) -> Box<dyn Reader> {
        Box::new(Self {
            text: String::new(),
            parse,
        })
    }
}

impl Reader for Whole {
    fn read(&mut self, _: Stream, text: &str) -> Vec<Found> {
        if self.text.len() < MOST {
            self.text.push_str(text);
        }
        Vec::new()
    }

    fn end(self: Box<Self>, _: &JobResult) -> Ending {
        Ending {
            found: (self.parse)(&self.text),
            said: super::tail(&self.text, 3000).to_owned(),
            ..Ending::default()
        }
    }
}

/// The names of functions that `declares` finds in the lines of a file.
pub(crate) fn functions<'t>(
    text: &'t str,
    declares: impl Fn(&[&'t str], usize) -> Option<&'t str>,
) -> Vec<Spot> {
    let lines: Vec<&str> = text.lines().collect();
    (0..lines.len())
        .filter_map(|line| {
            let name: String = declares(&lines, line)?
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            (!name.is_empty()).then_some(Spot {
                line,
                name,
                id: None,
                before: None,
            })
        })
        .collect()
}
