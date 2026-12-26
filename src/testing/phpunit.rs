//! PHP: `PHPUnit` 9 and newer, on this computer or in a run target.
//!
//! The list is the XML of `--list-tests-xml`. A run writes two reports, both on its own streams:
//! service messages of `TeamCity` on the standard output, which come at once and survive a
//! program that dies, and `JUnit` XML on the standard error at the end, which knows the
//! differences between values and tells failures from errors and risky tests. So no report is a
//! file: nothing is left in the project, two runs never meet, a target needs no path that both
//! sides see, and its user need not be able to write anywhere. `JUnit` XML cannot go to the
//! standard output, because `PHPUnit` 10 and 11 then close that stream too early and fail.

mod filter;
mod list;
mod report;

use super::php;
use super::runner::{Call, Kit, Pick, Project, Reader, Spot};
use crate::workspace::JobResult;
use std::path::{Component, Path};

pub(crate) struct Phpunit;

/// The files with settings that `PHPUnit` finds by itself, in its order. Version 9 does not know
/// the second one, so it is always named.
const SETTINGS: [&str; 3] = ["phpunit.xml", "phpunit.dist.xml", "phpunit.xml.dist"];

/// The options that make the two reports, and leave out those that the settings of the project
/// write into files.
const REPORTS: [&str; 5] = [
    "--no-logging",
    "--teamcity",
    "--log-junit",
    "php://stderr",
    "--colors=never",
];

/// The report of events, which alone names the tests with warnings.
const EVENTS: [&str; 2] = ["--log-events-text", "php://stderr"];

/// The last version that lets a doc comment make a test.
const LAST_ANNOTATED: u32 = 11;

/// Where Composer puts the programs of packages, relative to the project.
fn programs(root: &Path) -> String {
    let settings: serde_json::Value =
        crate::workspace::read_json(&root.join("composer.json")).unwrap_or_default();
    let setting = |name: &str| settings["config"][name].as_str().map(str::to_owned);
    let directory = setting("bin-dir").map_or_else(
        || setting("vendor-dir").map(|vendor| format!("{}/bin", vendor.trim_end_matches('/'))),
        |bin| {
            let vendor = setting("vendor-dir").unwrap_or_else(|| "vendor".into());
            Some(bin.replace("{$vendor-dir}", &vendor))
        },
    );
    // The project is not trusted: nothing here may look like an option or lead out.
    directory
        .filter(|directory| {
            let mut parts = Path::new(directory).components();
            !directory.starts_with('-') && parts.all(|part| matches!(part, Component::Normal(_)))
        })
        .unwrap_or_else(|| "vendor/bin".into())
}

pub(super) fn program(root: &Path) -> String {
    format!("{}/phpunit", programs(root).trim_end_matches('/'))
}

/// The program with what it needs to find the tests.
fn base(root: &Path) -> Vec<String> {
    let mut args = vec![program(root)];
    let settings = SETTINGS.iter().find(|file| root.join(file).is_file());
    if settings == Some(&SETTINGS[1]) {
        args.extend(["--configuration".into(), SETTINGS[1].into()]);
    }
    args
}

/// Without settings only a path tells where the tests are.
fn default_path(root: &Path) -> Option<String> {
    if SETTINGS.iter().any(|file| root.join(file).is_file()) {
        return None;
    }
    ["tests", "test"]
        .into_iter()
        .find(|directory| root.join(directory).is_dir())
        .map(str::to_owned)
}

/// The file of the tests, when all are of one class that has the name of its file. Then only
/// this file has to be read.
fn one_file(picks: &[Pick]) -> Option<&str> {
    let first = picks.first()?;
    let file = first.file.as_deref()?;
    let (class, _) = first.id.rsplit_once("::")?;
    let same = picks.iter().all(|pick| {
        pick.id
            .rsplit_once("::")
            .is_some_and(|(other, _)| other == class)
    });
    let name = file.rsplit(['/', '\\']).next()?.strip_suffix(".php")?;
    (same && name == php::short(class) && !file.starts_with('-')).then_some(file)
}

/// The options that keep results of a run out of the project. Since version 13.4 a run does not
/// start when the cache directory in the settings cannot be written, even if nothing goes there.
fn without_cache(project: &Project) -> Vec<&str> {
    let directory = ["--cache-directory", project.temporary.as_str()];
    match project.version {
        None => Vec::new(),
        Some((..=9, _)) => vec!["--do-not-cache-result"],
        Some((13, 4..) | (14.., _)) => {
            let mut options = directory.to_vec();
            options.extend([
                "--do-not-record-test-run-history",
                "--do-not-cache-test-index",
            ]);
            options
        }
        Some(_) => {
            let mut options = directory.to_vec();
            options.push("--do-not-cache-result");
            options
        }
    }
}

impl Phpunit {
    fn calls(project: &Project, reports: &[&str], picks: &[Pick]) -> Vec<Call> {
        let path = one_file(picks)
            .map(str::to_owned)
            .or_else(|| default_path(&project.root));
        let mut start = base(&project.root);
        start.extend(reports.iter().map(|option| (*option).to_owned()));
        let call = |filter: Option<String>| {
            let filter = filter.map(|filter| ["--filter".to_owned(), filter]);
            let args = start.iter().cloned();
            Call {
                program: "php".into(),
                args: args
                    .chain(filter.into_iter().flatten())
                    .chain(path.clone())
                    .collect(),
            }
        };
        if picks.is_empty() {
            return vec![call(None)];
        }
        let filters = filter::filters(picks).into_iter();
        filters.map(|filter| call(Some(filter))).collect()
    }
}

impl Kit for Phpunit {
    fn name(&self) -> &'static str {
        "PHPUnit"
    }

    fn detect(&self, root: &Path) -> bool {
        let settings = SETTINGS.iter().any(|file| root.join(file).is_file());
        settings || root.join(program(root)).is_file()
    }

    fn extension(&self) -> &'static str {
        "php"
    }

    fn travels(&self) -> bool {
        true
    }

    fn program(&self) -> &'static str {
        "phpunit"
    }

    fn is_exact(&self) -> bool {
        true
    }

    fn list(&self, project: &Project) -> Call {
        let mut args = base(&project.root);
        // Even a list makes the files of the settings.
        args.push("--no-logging".into());
        if project.version.is_some_and(|(major, _)| major >= 10) {
            args.extend(["--cache-directory".into(), project.temporary.clone()]);
        }
        args.extend(["--list-tests-xml".into(), "php://stdout".into()]);
        args.extend(default_path(&project.root));
        Call {
            program: "php".into(),
            args,
        }
    }

    fn list_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(list::List::new(program(&project.root)))
    }

    fn run(&self, project: &Project, picks: &[Pick]) -> Vec<Call> {
        let mut reports = REPORTS.to_vec();
        reports.extend(without_cache(project));
        if project.version.is_some_and(|(major, _)| major >= 11) {
            reports.extend(EVENTS);
        }
        Self::calls(project, &reports, picks)
    }

    fn run_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(report::Run::new(program(&project.root)))
    }

    fn line(&self, project: &Project, picks: &[Pick]) -> String {
        let lines = Self::calls(project, &[], picks).into_iter().map(|call| {
            let words: Vec<_> = std::iter::once(call.program).chain(call.args).collect();
            crate::runs::command_line(&words)
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    fn spots(&self, path: &Path, text: &str) -> Vec<Spot> {
        php::tests(path, text)
            .into_iter()
            .map(|test| Spot {
                line: test.line,
                id: Some(format!("{}::{}", test.class, test.method)),
                name: test.method,
                before: test.annotated.then_some(LAST_ANNOTATED + 1),
            })
            .collect()
    }
}

/// Splits `testAdd with data set "a b"` into the method and what tells the data set: `#0`,
/// `"a b"`, or another addition as it is.
fn split(test: &str) -> (&str, Option<String>) {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii();
    let end = test.find(|c| !word(c)).unwrap_or(test.len());
    let (method, rest) = test.split_at(end);
    let label = rest.strip_prefix(" with data set ").unwrap_or(rest.trim());
    (method, (!label.is_empty()).then(|| label.to_owned()))
}

/// What tells a data set, from its key: `#0` for a number, and otherwise the key in quotes.
fn label(key: &str) -> String {
    let number = !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit());
    if number {
        format!("#{key}")
    } else {
        format!("\"{key}\"")
    }
}

/// Reads the version out of `PHPUnit 11.5.58 by Sebastian Bergmann`.
fn version(text: &str) -> Option<(u32, u32)> {
    text.match_indices("PHPUnit ").find_map(|(at, start)| {
        let mut numbers = text[at + start.len()..].split(['.', '-', ' ']);
        let major = numbers.next()?.parse().ok()?;
        Some((major, numbers.next()?.parse().ok()?))
    })
}

/// Why nothing could start, when that is known.
fn missing(program: &str, said: &str, result: &JobResult) -> Option<String> {
    if let JobResult::Failed(error) = result {
        return Some(t!("testing.phpunit.no_php", error = error).into_owned());
    }
    let sentence = format!("Could not open input file: {program}");
    said.contains(&sentence)
        .then(|| t!("testing.phpunit.missing", program = program).into_owned())
}

#[cfg(test)]
mod tests;
