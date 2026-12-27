//! Go: `go test`, whose events come as JSON while the tests run.
//!
//! Subtests are the data sets of their test. The console of a run configuration shows the text
//! that `go test` writes without `-json`.

use super::runner::{
    Call, Ending, Kit, Lines, Pick, Project, Reader, Said, Screen, Spot, Stream, functions,
    has_option, program_name, without_option,
};
use super::{Case, Found, Scope, Status, Title, sorted, tail};
use crate::workspace::JobResult;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub(crate) struct Go;

/// More text than one test can say anything useful with.
const LONGEST: usize = 256 * 1024;

/// The words after `test` that run exactly these tests, once for each program.
fn chosen(picks: &[Pick]) -> Vec<Vec<String>> {
    let mut calls = Vec::new();
    let mut whole: Vec<&str> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut packages: Vec<&str> = Vec::new();
    let mut subtests: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for pick in picks {
        if pick.suite {
            whole.push(&pick.id);
            continue;
        }
        let Some((package, name)) = pick.id.split_once("::") else {
            continue;
        };
        if let Some(set) = &pick.set {
            subtests.entry(&pick.id).or_default().push(set);
            continue;
        }
        names.push(regex::escape(name));
        packages.push(package);
    }
    let words = |filter: Option<String>, mut packages: Vec<&str>| {
        packages.sort_unstable();
        packages.dedup();
        let filter = filter.map(|filter| vec!["-run".to_owned(), filter]);
        let packages = packages.into_iter().map(str::to_owned);
        filter.into_iter().flatten().chain(packages).collect()
    };
    if !whole.is_empty() {
        calls.push(words(None, whole));
    }
    if !names.is_empty() {
        let filter = format!("^({})$", names.join("|"));
        calls.push(words(Some(filter), packages));
    }
    for (id, sets) in subtests {
        let Some((package, name)) = id.split_once("::") else {
            continue;
        };
        let level = |name: &str| format!("^{}$", regex::escape(name));
        let below = if let [one] = sets.as_slice() {
            one.split('/').map(level).collect::<Vec<_>>().join("/")
        } else {
            // One pattern for each level cannot tell the paths apart, so it stops at the first.
            let firsts = sets.iter().filter_map(|set| set.split('/').next());
            let mut firsts: Vec<_> = firsts.map(regex::escape).collect();
            firsts.dedup();
            format!("^({})$", firsts.join("|"))
        };
        let filter = format!("{}/{below}", level(name));
        calls.push(words(Some(filter), vec![package]));
    }
    calls
}

impl Kit for Go {
    fn name(&self) -> &'static str {
        "go test"
    }

    fn detect(&self, root: &Path) -> bool {
        root.join("go.mod").is_file()
    }

    fn extension(&self) -> &'static str {
        "go"
    }

    fn list(&self, _: &Project) -> Call {
        Call::new("go", ["test", "-list", ".*", "./..."])
    }

    fn run(&self, _: &Project, picks: &[Pick]) -> Vec<Call> {
        if picks.is_empty() {
            return vec![Call::new("go", ["test", "-json", "./..."])];
        }
        let calls = chosen(picks).into_iter().map(|words| {
            let start = ["test", "-json"].map(str::to_owned);
            Call {
                program: "go".into(),
                args: start.into_iter().chain(words).collect(),
            }
        });
        calls.collect()
    }

    fn list_reader(&self, _: &Project) -> Box<dyn Reader> {
        Box::new(List::default())
    }

    fn run_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(Run {
            module: module(&project.root),
            ..Run::default()
        })
    }

    fn line(&self, project: &Project, picks: &[Pick]) -> String {
        let calls = self.run(project, picks).into_iter().map(|call| {
            let args = call.args.into_iter().filter(|arg| arg != "-json");
            // `$` and `|` mean something to a shell.
            let words = args.map(|arg| {
                if arg.contains(['$', '|', '(']) {
                    format!("'{arg}'")
                } else {
                    arg
                }
            });
            format!("{} {}", call.program, words.collect::<Vec<_>>().join(" "))
        });
        calls.collect::<Vec<_>>().join("\n")
    }

    fn lists_sets(&self) -> bool {
        false
    }

    fn spots(&self, _: &Path, text: &str) -> Vec<Spot> {
        functions(text, |lines, index| {
            let rest = lines[index].trim_start().strip_prefix("func ")?;
            rest.starts_with("Test").then_some(rest)
        })
    }

    fn place<'c>(&self, case: &'c Case) -> Option<&'c str> {
        case.suite()
    }

    fn follow(&self, _: &Project, command: &Call, picks: &[Pick]) -> Option<Vec<Call>> {
        let test = command.args.iter().position(|arg| arg == "test")?;
        // `go -C directory test` is the only thing that can stand before it.
        let before = &command.args[..test];
        let known = before.is_empty() || matches!(before, [flag, _] if flag == "-C");
        if program_name(&command.program) != "go" || !known {
            return None;
        }
        let args = &command.args[test + 1..];
        // What follows is for the tests and not for Go.
        let end = args
            .iter()
            .position(|arg| matches!(&**arg, "-args" | "--args"));
        let (own, rest) = args.split_at(end.unwrap_or(args.len()));
        // Without a dash the option is the same with one more.
        let silent = ["json", "list", "c", "n", "h", "help"];
        let silent = silent.map(|name| [format!("-{name}"), format!("--{name}")]);
        let silent: Vec<&str> = silent.iter().flatten().map(String::as_str).collect();
        if has_option(own, &silent) {
            return None;
        }
        let call = |own: Vec<String>, words: Vec<String>| {
            let start = before.iter().cloned();
            let start = start.chain(["test".to_owned(), "-json".to_owned()]);
            Call {
                program: command.program.clone(),
                args: start
                    .chain(own)
                    .chain(words)
                    .chain(rest.iter().cloned())
                    .collect(),
            }
        };
        if picks.is_empty() {
            return Some(vec![call(own.to_vec(), Vec::new())]);
        }
        let own = without_packages(&without_option(own, &["-run", "--run", "-test.run"]));
        let calls = chosen(picks).into_iter();
        Some(calls.map(|words| call(own.clone(), words)).collect())
    }

    fn screen(&self, call: &Call) -> Box<dyn Screen> {
        let on = ["-v", "--v", "-test.v", "-v=true", "-v=test2json"];
        Box::new(Text {
            chatty: call.args.iter().any(|arg| on.contains(&arg.as_str())),
            ..Text::default()
        })
    }
}

/// Leaves out the packages, for a run that names its own. They stand together, and a flag with
/// a value can be before them, so only words that look like packages go.
fn without_packages(args: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for arg in args {
        let word = !arg.starts_with('-');
        let after_flag = kept.last().is_some_and(|last| {
            let flag = last.trim_start_matches('-');
            // Those that take no value. A package can stand right behind them.
            let alone = [
                "v",
                "race",
                "msan",
                "asan",
                "cover",
                "short",
                "failfast",
                "a",
                "x",
                "work",
                "benchmem",
                "fullpath",
                "trimpath",
                "linkshared",
                "modcacherw",
                "i",
            ];
            last.starts_with('-') && !flag.contains('=') && !alone.contains(&flag)
        });
        if !word || after_flag {
            kept.push(arg.clone());
        }
    }
    kept
}

/// The name of the module of the project, with which the names of its packages start.
fn module(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("go.mod")).ok()?;
    let mut names = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("module "));
    let name = names.next()?.split("//").next()?.trim();
    Some(name.trim_matches('"').to_owned())
}

#[derive(Default)]
struct List {
    lines: Lines,
    names: Vec<String>,
    ids: Vec<String>,
    said: Said,
}

impl List {
    fn line(&mut self, line: &str) {
        self.said.line(line);
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["ok", package, ..] => {
                let names = self.names.drain(..);
                self.ids
                    .extend(names.map(|name| format!("{package}::{name}")));
            }
            [name] if name.starts_with("Test") || name.starts_with("Example") => {
                self.names.push((*name).to_owned());
            }
            _ => {}
        }
    }
}

impl Reader for List {
    fn read(&mut self, _: Stream, text: &str) -> Vec<Found> {
        for line in self.lines.take(text) {
            self.line(&line);
        }
        Vec::new()
    }

    fn end(mut self: Box<Self>, _: &JobResult) -> Ending {
        let rest = self.lines.rest();
        self.line(&rest);
        let found = sorted(self.ids).into_iter();
        Ending {
            found: found
                .map(|found| Found {
                    title: title(&found.id),
                    ..found
                })
                .collect(),
            said: self.said.text(),
            ..Ending::default()
        }
    }
}

fn title(id: &str) -> Option<Title> {
    let (package, name) = id.split_once("::")?;
    Some(Title {
        suite: package.to_owned(),
        group: String::new(),
        name: name.to_owned(),
    })
}

/// One line of `go test -json`.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Event {
    action: String,
    #[serde(default)]
    package: String,
    test: Option<String>,
    #[serde(default)]
    output: String,
    elapsed: Option<f64>,
}

impl Event {
    /// Neither the text of a test nor of its package, but what `go test` writes about them.
    fn is_frame(&self) -> bool {
        let line = self.output.trim_start();
        ["=== RUN ", "=== PAUSE ", "=== CONT ", "=== NAME "]
            .iter()
            .any(|start| line.starts_with(start))
            || ["--- PASS: ", "--- SKIP: ", "--- FAIL: "]
                .iter()
                .any(|start| line.starts_with(start))
    }

    fn time(&self) -> Option<Duration> {
        Duration::try_from_secs_f64(self.elapsed?).ok()
    }
}

#[derive(Default)]
struct Run {
    module: Option<String>,
    output: Lines,
    errors: Lines,
    /// The tests that run, by package and name, with what they printed.
    running: BTreeMap<(String, String), String>,
    /// What the compiler said about packages that cannot be built.
    unbuilt: String,
    said: Said,
}

impl Run {
    fn line(&mut self, line: &str, results: &mut Vec<Found>) {
        let Ok(event) = serde_json::from_str::<Event>(line) else {
            self.said.line(line);
            return;
        };
        let status = match event.action.as_str() {
            "build-output" => {
                self.said.line(event.output.trim_end());
                self.unbuilt.push_str(&event.output);
                return;
            }
            "output" => {
                self.printed(&event);
                return;
            }
            "run" => Status::Running,
            "pass" => Status::Passed,
            "fail" => Status::Failed,
            "skip" => Status::Skipped,
            _ => return,
        };
        let time = event.time();
        let Some(test) = event.test else {
            self.end_package(event.package, status, time, results);
            return;
        };
        let key = (event.package, test);
        if status == Status::Running {
            results.push(Found::of(&key, status));
            self.running.insert(key, String::new());
            return;
        }
        let output = self.running.remove(&key).unwrap_or_default();
        results.push(Found {
            output: output.trim_end().to_owned(),
            time,
            ..Found::of(&key, status)
        });
    }

    fn printed(&mut self, event: &Event) {
        let Some(test) = &event.test else {
            self.said.line(event.output.trim_end());
            return;
        };
        if event.is_frame() {
            return;
        }
        let key = (event.package.clone(), test.clone());
        let Some(kept) = self.running.get_mut(&key) else {
            return;
        };
        if kept.len() < LONGEST {
            let directory = self
                .module
                .as_ref()
                .and_then(|module| event.package.strip_prefix(module.as_str()))
                .map_or("", |rest| rest.trim_start_matches('/'));
            kept.push_str(&in_project(&event.output, directory));
        }
    }

    fn end_package(
        &mut self,
        package: String,
        status: Status,
        time: Option<Duration>,
        results: &mut Vec<Found>,
    ) {
        // The program of the package died, and older versions say so only about the package.
        let left: Vec<_> = self
            .running
            .keys()
            .filter(|(of, _)| *of == package)
            .cloned()
            .collect();
        for key in left {
            let output = self.running.remove(&key).unwrap_or_default();
            if status == Status::Failed {
                results.push(Found {
                    output,
                    ..Found::of(&key, Status::Errored)
                });
            }
        }
        if status != Status::Skipped {
            results.push(Found {
                scope: Scope::Suite,
                time,
                ..Found::new(package, Status::Unknown)
            });
        }
    }
}

impl Found {
    /// A test of Go, or a subtest below its test.
    fn of((package, test): &(String, String), status: Status) -> Self {
        let (name, set) = match test.split_once('/') {
            Some((name, set)) => (name, Some(set.to_owned())),
            None => (test.as_str(), None),
        };
        let id = format!("{package}::{name}");
        Self {
            title: title(&id),
            set,
            ..Self::new(id, status)
        }
    }
}

/// `calc_test.go:9: text` names a file without its directory. With it the line can be opened.
fn in_project(line: &str, directory: &str) -> String {
    let text = line.trim_start();
    let named = text.split_once(".go:").is_some_and(|(file, rest)| {
        !file.is_empty()
            && !file.contains(['/', '\\', ' ', ':'])
            && rest.starts_with(|c: char| c.is_ascii_digit())
    });
    if !named || directory.is_empty() {
        return line.to_owned();
    }
    let indent = &line[..line.len() - text.len()];
    format!("{indent}{directory}/{text}")
}

impl Reader for Run {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let mut results = Vec::new();
        match stream {
            Stream::Output => {
                for line in self.output.take(text) {
                    self.line(&line, &mut results);
                }
            }
            Stream::Errors => {
                for line in self.errors.take(text) {
                    self.said.line(&line);
                }
            }
        }
        results
    }

    fn end(mut self: Box<Self>, result: &JobResult) -> Ending {
        let mut found = Vec::new();
        let rest = self.output.rest();
        self.line(&rest, &mut found);
        let rest = self.errors.rest();
        self.said.line(&rest);
        let unbuilt = tail(self.unbuilt.trim(), 6000);
        Ending {
            found,
            problem: (!unbuilt.is_empty())
                .then(|| t!("testing.go.unbuilt", output = unbuilt).into_owned()),
            said: self.said.text(),
            whole: matches!(result, JobResult::Exited(_)),
            ..Ending::default()
        }
    }
}

/// The text that `go test` writes without `-json`.
#[derive(Default)]
struct Text {
    /// The person asked for `-v`, so everything is shown at once.
    chatty: bool,
    output: Lines,
    /// What each package that runs has written. It is shown when the package failed.
    packages: BTreeMap<String, Written>,
}

/// The lines of a package, each with its test.
#[derive(Default)]
struct Written {
    lines: Vec<(Option<String>, String)>,
    length: usize,
}

impl Written {
    fn text(self) -> String {
        self.lines.into_iter().map(|(_, line)| line).collect()
    }
}

impl Text {
    fn line(&mut self, line: &str) -> String {
        let Ok(event) = serde_json::from_str::<Event>(line) else {
            return format!("{line}\n");
        };
        match event.action.as_str() {
            "build-output" => event.output,
            "output" if self.chatty => event.output,
            "output" => {
                let line = event.output.trim_start();
                // As `go test` does, it says nothing about what went well.
                let fine = event.is_frame() && !line.starts_with("--- FAIL: ");
                if !fine {
                    let kept = self.packages.entry(event.package).or_default();
                    if kept.length < LONGEST {
                        kept.length += event.output.len();
                        kept.lines.push((event.test, event.output));
                    }
                }
                String::new()
            }
            "pass" | "fail" | "skip" if event.test.is_none() => {
                let kept = self.packages.remove(&event.package).unwrap_or_default();
                let kept = kept.text();
                if event.action == "fail" {
                    return kept;
                }
                // Only the line about the package.
                let package = kept
                    .lines()
                    .rev()
                    .find(|line| line.split_whitespace().any(|word| word == event.package));
                package.map_or_else(String::new, |line| format!("{line}\n"))
            }
            // What a test told with `t.Log` is shown only when it failed.
            "pass" | "skip" => {
                if let Some(kept) = self.packages.get_mut(&event.package) {
                    kept.lines.retain(|(test, line)| {
                        *test != event.test || !line.trim_start().contains(".go:")
                    });
                }
                String::new()
            }
            _ => String::new(),
        }
    }
}

impl Screen for Text {
    fn show(&mut self, stream: Stream, text: &str) -> String {
        if stream == Stream::Errors {
            return text.to_owned();
        }
        let lines = self.output.take(text);
        lines.iter().map(|line| self.line(line)).collect()
    }

    fn end(&mut self) -> String {
        let rest = self.output.rest();
        let mut text = if rest.is_empty() {
            String::new()
        } else {
            self.line(&rest)
        };
        // It was stopped.
        let left = std::mem::take(&mut self.packages).into_values();
        text.extend(left.map(Written::text));
        text
    }
}

#[cfg(test)]
mod tests;
