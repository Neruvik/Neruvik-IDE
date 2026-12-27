//! PHP: `PHPUnit` 9 and newer, on this computer or in a run target.
//!
//! The list is the XML of `--list-tests-xml`. A run writes two reports, both on its own streams:
//! service messages of `TeamCity` on the standard output, which come at once and survive a
//! program that dies, and `JUnit` XML on the standard error at the end, which knows the
//! differences between values and tells failures from errors and risky tests. So no report is a
//! file: nothing is left in the project, two runs never meet, a target needs no path that both
//! sides see, and its user need not be able to write anywhere. `JUnit` XML cannot go to the
//! standard output, because `PHPUnit` 10 and 11 then close that stream too early and fail.
//!
//! A run configuration keeps its usual output. `--log-teamcity php://stderr` writes the messages
//! beside it in all versions, and nothing else of the output changes.

mod filter;
mod list;
mod report;

use super::php_command::{Script, WithoutReports};
use super::runner::{
    Call, Kit, Pick, Project, Reader, Screen, Spot, has_option, program_name, without_option,
};
use super::{Case, codeception, composer, php};
use crate::workspace::JobResult;
use std::path::Path;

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

pub(super) fn program(root: &Path) -> String {
    format!("{}/phpunit", composer::bin(root))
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

/// The reports that a run writes already. An option on the command line would replace them.
#[derive(Debug, Default, PartialEq)]
struct OwnReports {
    teamcity: bool,
    junit: bool,
}

/// Looks for reports in the arguments and in the settings of the project.
fn own_reports(root: &Path, args: &[String]) -> OwnReports {
    let named = args.iter().enumerate().find_map(|(at, arg)| {
        if arg == "-c" || arg == "--configuration" {
            return args.get(at + 1).cloned();
        }
        arg.strip_prefix("--configuration=").map(str::to_owned)
    });
    let ignored = has_option(args, &["--no-configuration", "--no-logging"]);
    let files: Vec<_> = match &named {
        Some(path) => {
            let path = root.join(path);
            let inside = SETTINGS.iter().map(|file| path.join(file));
            std::iter::once(path.clone()).chain(inside).collect()
        }
        None => SETTINGS.iter().map(|file| root.join(file)).collect(),
    };
    let text = files
        .iter()
        .filter(|_| !ignored)
        .find_map(|file| std::fs::read_to_string(file).ok())
        .unwrap_or_default();
    let has = |kind: &str| {
        // Version 9 has `<log type="junit" …/>` too.
        [format!("<{kind} "), format!("type=\"{kind}\"")]
            .iter()
            .any(|sign| text.contains(sign))
    };
    OwnReports {
        teamcity: has_option(args, &["--log-teamcity"]) || has("teamcity"),
        junit: has_option(args, &["--log-junit"]) || has("junit"),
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
        // Codeception needs PHPUnit, so its program alone says nothing there.
        settings || root.join(program(root)).is_file() && !codeception::configured(root)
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

    fn levels<'c>(&self, case: &'c Case) -> Vec<&'c str> {
        php::levels(case.group())
    }

    fn follow(&self, project: &Project, command: &Call, picks: &[Pick]) -> Option<Vec<Call>> {
        let script = Script::of(command)?;
        let name = program_name(script.path);
        if !matches!(name, "phpunit" | "phpunit.phar" | "simple-phpunit") {
            return None;
        }
        // These run no tests, or write the messages in place of the usual output already.
        let other = [
            "--help",
            "-h",
            "--version",
            "--check-version",
            "--atleast-version",
            "--generate-configuration",
            "--migrate-configuration",
            "--list-suites",
            "--list-groups",
            "--list-tests",
            "--list-tests-xml",
            "--list-test-files",
            "--warm-coverage-cache",
            "--teamcity",
        ];
        let own = own_reports(&project.root, script.args);
        if has_option(script.args, &other) || own.teamcity {
            return None;
        }
        let mut start = script.php.to_vec();
        if script.by_php {
            start.push(script.path.to_owned());
        }
        start.extend(["--log-teamcity", "php://stderr"].map(str::to_owned));
        if !own.junit {
            start.extend(["--log-junit", "php://stderr"].map(str::to_owned));
        }
        let call = |filter: Option<String>| {
            let args = start.iter().cloned();
            let args = match filter {
                // The option can stand there only once.
                Some(filter) => args
                    .chain(["--filter".to_owned(), filter])
                    .chain(without_option(script.args, &["--filter"]))
                    .collect(),
                None => args.chain(script.args.iter().cloned()).collect(),
            };
            Call {
                program: command.program.clone(),
                args,
            }
        };
        if picks.is_empty() {
            return Some(vec![call(None)]);
        }
        let filters = filter::filters(picks).into_iter();
        Some(filters.map(|filter| call(Some(filter))).collect())
    }

    fn screen(&self, _: &Call) -> Box<dyn Screen> {
        Box::new(WithoutReports::default())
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
