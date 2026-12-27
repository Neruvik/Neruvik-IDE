//! PHP: Codeception 4 and newer, on this computer or in a run target.
//!
//! Codeception writes reports only into files of its output directory, and lists only tests with
//! scenarios. So Neruvik gives `php -r` a script of its own (`codeception/neruvik.php`): nothing
//! has to exist where the tests run, and names from the project reach it only as arguments. For a
//! list it loads the tests with the loader of Codeception. For a run it starts `codecept run` with
//! one more extension, which tells what happens in service messages of `TeamCity` on the standard
//! error, and keeps the output directory out of the project.
//!
//! The ID of a test is its suite, `::`, and then `Class:method`, the file of a Cept or
//! `file.feature:Scenario`, with paths relative to the directory of the suite.

mod report;
mod select;

use super::php_command::{Script, WithoutReports};
use super::runner::{Call, Kit, Pick, Project, Reader, Screen, Spot, has_option};
use super::{Case, Title, composer, php};
use std::path::Path;

pub(crate) struct Codeception;

/// The files with settings that Codeception finds.
const SETTINGS: [&str; 2] = ["codeception.yml", "codeception.dist.yml"];

const SCRIPT: &str = include_str!("codeception/neruvik.php");

/// The script without the tag that opens a file, which `php -r` does not take.
fn script() -> String {
    let code = SCRIPT.split_once('\n').map_or("", |(_, code)| code);
    code.to_owned()
}

/// Whether the project has settings of Codeception.
pub(super) fn configured(root: &Path) -> bool {
    SETTINGS.iter().any(|file| root.join(file).is_file())
}

fn program(root: &Path) -> String {
    format!("{}/codecept", composer::bin(root))
}

/// Whether the text of a file alone says that it is a test of Codeception, when `PHPUnit` could
/// run it too.
pub(super) fn owns_text(path: &Path, text: &str) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.unwrap_or_default();
    let php = name.strip_suffix(".php");
    php.is_some_and(|name| name.ends_with("Cest") || name.ends_with("Cept"))
        || name
            .rsplit_once('.')
            .is_some_and(|(_, end)| end == "feature")
        || php.is_some()
            && php::classes(text).iter().any(|class| {
                class.concrete && class.parent.as_deref() == Some("Codeception\\Test\\Unit")
            })
}

/// What an ID says after its suite.
#[derive(Debug, PartialEq)]
enum Locator<'a> {
    Method { class: &'a str, method: &'a str },
    Cept { file: &'a str },
    Feature { file: &'a str, title: &'a str },
    Other(&'a str),
}

impl<'a> Locator<'a> {
    fn of(rest: &'a str) -> Self {
        if let Some(at) = rest.find(".feature:") {
            let (file, title) = rest.split_at(at + ".feature".len());
            return Self::Feature {
                file,
                title: &title[1..],
            };
        }
        if rest.ends_with("Cept.php") {
            return Self::Cept { file: rest };
        }
        match rest.rsplit_once(':') {
            Some((class, method)) => Self::Method { class, method },
            None => Self::Other(rest),
        }
    }
}

/// The name of a file without its directories and the extension.
fn stem(file: &str) -> &str {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The names under which the test with this ID is shown.
fn title(id: &str) -> Title {
    let (suite, rest) = id.split_once("::").unwrap_or(("", id));
    let (group, name) = match Locator::of(rest) {
        Locator::Method { class, method } => (class.to_owned(), method),
        Locator::Cept { file } => {
            let folder = file.rsplit_once('/').map(|(folder, _)| folder);
            let group = folder.map_or_else(|| "Cept".to_owned(), |it| format!("Cept: {it}"));
            (group, stem(file))
        }
        Locator::Feature { file, title } => (file.to_owned(), title),
        Locator::Other(name) => (String::new(), name),
    };
    Title {
        suite: suite.to_owned(),
        group,
        name: name.to_owned(),
    }
}

/// A word for a shell, where a filter has characters that must stay as they are.
fn word(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_./-:,".contains(&byte);
    if !text.is_empty() && text.bytes().all(plain) {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The options among the arguments of `codecept run`, without the suite, the test and a filter.
fn options(args: &[String]) -> Vec<String> {
    // Those that take the next word.
    const VALUES: [&str; 14] = [
        "-o",
        "--override",
        "-e",
        "--ext",
        "--env",
        "-g",
        "--group",
        "-s",
        "--skip",
        "-x",
        "--skip-group",
        "--seed",
        "-c",
        "--config",
    ];
    let mut kept = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--filter" {
            args.next();
        } else if arg.starts_with('-') && !arg.starts_with("--filter=") {
            kept.push(arg.clone());
            if VALUES.contains(&arg.as_str()) {
                kept.extend(args.next().cloned());
            }
        }
    }
    kept
}

impl Codeception {
    /// `php -r <script> -- <autoload> <mode> <program> …`.
    fn call(project: &Project, mode: &str, rest: impl IntoIterator<Item = String>) -> Call {
        let autoload = format!("{}/autoload.php", composer::vendor(&project.root));
        let start = [
            "-r".to_owned(),
            script(),
            "--".to_owned(),
            autoload,
            mode.to_owned(),
            program(&project.root),
        ];
        Call {
            program: "php".into(),
            args: start.into_iter().chain(rest).collect(),
        }
    }
}

impl Kit for Codeception {
    fn name(&self) -> &'static str {
        "Codeception"
    }

    fn detect(&self, root: &Path) -> bool {
        configured(root)
    }

    fn extension(&self) -> &'static str {
        "php"
    }

    fn owns(&self, path: &Path) -> bool {
        path.extension()
            .is_some_and(|found| found == "php" || found == "feature")
    }

    fn travels(&self) -> bool {
        true
    }

    fn program(&self) -> &'static str {
        "codecept"
    }

    fn is_exact(&self) -> bool {
        true
    }

    fn levels<'c>(&self, case: &'c Case) -> Vec<&'c str> {
        let mut levels = vec![case.suite().unwrap_or_default()];
        levels.extend(php::levels(case.group()));
        levels
    }

    /// The program is started by the script, with the arguments as they are.
    fn follow(&self, project: &Project, command: &Call, picks: &[Pick]) -> Option<Vec<Call>> {
        let script = Script::of(command)?;
        let path = script.path.trim_start_matches("./");
        // Without the packages of the project the script cannot work.
        if path != program(&project.root) || script.args.first().is_none_or(|word| word != "run") {
            return None;
        }
        if has_option(script.args, &["--help", "-h", "--version", "-V"]) {
            return None;
        }
        let autoload = format!("{}/autoload.php", composer::vendor(&project.root));
        let start = script.php.iter().cloned().chain([
            "-r".to_owned(),
            self::script(),
            "--".to_owned(),
            autoload,
            "follow".to_owned(),
            path.to_owned(),
        ]);
        let start: Vec<_> = start.collect();
        let php = if script.by_php {
            command.program.as_str()
        } else {
            "php"
        };
        let call = |args: Vec<String>| Call {
            program: php.to_owned(),
            args: start.iter().cloned().chain(args).collect(),
        };
        if picks.is_empty() {
            return Some(vec![call(script.args.to_vec())]);
        }
        let options = options(&script.args[1..]);
        // Version 4 cannot run every data set alone, and no list told the version here.
        let version = project
            .version
            .or_else(|| composer::installed(&project.root, "codeception/codeception"));
        let targets = select::targets(version, picks).into_iter();
        let calls = targets.map(|target| {
            let run = std::iter::once("run".to_owned()).chain(options.iter().cloned());
            let what = [Some("--".to_owned()), Some(target.what), target.file];
            call(run.chain(what.into_iter().flatten()).collect())
        });
        Some(calls.collect())
    }

    fn screen(&self, _: &Call) -> Box<dyn Screen> {
        Box::new(WithoutReports::default())
    }

    /// It has the script, which would fill what a person reads.
    fn shows_command(&self) -> bool {
        false
    }

    fn list(&self, project: &Project) -> Call {
        Self::call(project, "list", [])
    }

    fn list_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(report::List::new(program(&project.root)))
    }

    fn run(&self, project: &Project, picks: &[Pick]) -> Vec<Call> {
        let targets = select::targets(project.version, picks);
        targets
            .into_iter()
            .map(|target| {
                let args = [Some(target.what), target.file];
                Self::call(project, "run", args.into_iter().flatten())
            })
            .collect()
    }

    fn run_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(report::Run::new(program(&project.root)))
    }

    fn line(&self, project: &Project, picks: &[Pick]) -> String {
        let program = program(&project.root);
        let lines = select::targets(project.version, picks)
            .into_iter()
            .map(|target| {
                let what = Some(target.what).filter(|what| !what.is_empty());
                let words = [what, target.file].into_iter().flatten();
                let words: Vec<_> = words.map(|it| word(&it)).collect();
                let options = words.iter().any(|word| word.starts_with('-'));
                let end = if options { "-- " } else { "" };
                format!("{program} run {end}{}", words.join(" "))
                    .trim_end()
                    .to_owned()
            });
        lines.collect::<Vec<_>>().join("\n")
    }

    fn spots(&self, path: &Path, text: &str) -> Vec<Spot> {
        let file = path.file_name().and_then(|name| name.to_str());
        let file = file.unwrap_or_default();
        let spot = |line, name: &str| Spot {
            line,
            name: name.to_owned(),
            id: None,
            before: None,
        };
        if file.ends_with(".feature") {
            let scenarios = text.lines().enumerate().filter_map(|(line, text)| {
                let text = text.trim_start();
                let title = [
                    "Scenario:",
                    "Scenario Outline:",
                    "Scenario Template:",
                    "Example:",
                ]
                .iter()
                .find_map(|word| text.strip_prefix(word))?
                .trim();
                Some(spot(line, title))
            });
            return scenarios.collect();
        }
        if let Some(name) = file
            .strip_suffix(".php")
            .filter(|_| file.ends_with("Cept.php"))
        {
            return vec![spot(0, name)];
        }
        if file.ends_with("Cest.php") {
            let classes = php::classes(text).into_iter();
            let classes = classes.filter(|class| class.concrete && class.short().ends_with("Cest"));
            return classes
                .flat_map(|class| class.methods)
                .filter(|method| method.public && !method.name.starts_with('_'))
                .map(|method| spot(method.line, &method.name))
                .collect();
        }
        if !file.ends_with("Test.php") {
            return Vec::new();
        }
        php::tests(path, text)
            .into_iter()
            .map(|test| spot(test.line, &test.method))
            .collect()
    }
}

#[cfg(test)]
mod tests;
