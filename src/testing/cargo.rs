//! Rust: `cargo test`.
//!
//! Its text is read line by line: JSON and the times of single tests need the nightly compiler.
//! Cargo names each target on the standard error, before the program of the target writes its
//! tests to the standard output. The two streams do not keep their order, so targets and blocks
//! of tests are matched by their number and not by the moment in which they came.
//!
//! The ID of a test is its target, `::`, and then its name, such as
//! `src/lib.rs (shop)::cart::tests::adds`.

use super::runner::{
    Call, Ending, Kit, Lines, Pick, Project, Reader, Said, Spot, Stream, functions, has_option,
    program_name,
};
use super::{Case, Found, Scope, Status, Title, tail};
use crate::workspace::JobResult;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

pub(crate) struct Cargo;

/// More text than one failed test can say anything useful with.
const LONGEST: usize = 256 * 1024;

/// The options of Cargo itself that take a value as the next word.
const VALUES: [&str; 5] = ["--color", "--config", "-C", "-Z", "--manifest-path"];

/// The position of `test` in the arguments of Cargo.
fn subcommand(args: &[String]) -> Option<usize> {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if VALUES.contains(&arg.as_str()) {
            at += 2;
        } else if arg.starts_with(['-', '+']) {
            at += 1;
        } else {
            return matches!(arg.as_str(), "test" | "t").then_some(at);
        }
    }
    None
}

/// The option that makes Cargo run only this target, as far as its name tells which it is.
fn option(target: &str) -> Option<Vec<String>> {
    if target.starts_with(DOCS) {
        return Some(vec!["--doc".into()]);
    }
    let (path, rest) = target.rsplit_once(" (")?;
    let name = rest.split(')').next()?;
    // The file of a program has `_` where the name of its target can have `-`.
    let name = name.replace('_', "?");
    if path.ends_with("src/lib.rs") {
        Some(vec!["--lib".into()])
    } else if path.ends_with("src/main.rs") || path.contains("src/bin/") {
        Some(vec!["--bin".into(), name])
    } else if path.starts_with("tests/") {
        Some(vec!["--test".into(), name])
    } else if path.starts_with("examples/") {
        Some(vec!["--example".into(), name])
    } else {
        None
    }
}

/// The options for several targets; none when one of them has to be looked for in all.
fn options<'t>(targets: impl Iterator<Item = &'t str>) -> Vec<String> {
    let mut options: Vec<Vec<String>> = Vec::new();
    for target in targets {
        match option(target) {
            Some(one) if !options.contains(&one) => options.push(one),
            Some(_) => {}
            None => return Vec::new(),
        }
    }
    options.concat()
}

/// The words for Cargo, and those for the programs of the tests, that run exactly these tests.
fn chosen(picks: &[Pick]) -> Vec<(Vec<String>, Vec<String>)> {
    if picks.is_empty() {
        return vec![(Vec::new(), Vec::new())];
    }
    let mut calls = Vec::new();
    for pick in picks.iter().filter(|pick| pick.suite) {
        calls.push((options([pick.id.as_str()].into_iter()), Vec::new()));
    }
    // Tests in the documentation cannot run together with others.
    let single = picks.iter().filter(|pick| !pick.suite);
    let (docs, code): (Vec<_>, Vec<_>) = single
        .map(|pick| split(&pick.id))
        .partition(|(target, _)| target.starts_with(DOCS));
    for part in [code, docs] {
        if part.is_empty() {
            continue;
        }
        let targets = if part.iter().any(|(target, _)| target.is_empty()) {
            Vec::new()
        } else {
            options(part.iter().map(|(target, _)| *target))
        };
        let mut names = vec!["--exact".to_owned()];
        for (_, name) in part {
            if !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
        }
        calls.push((targets, names));
    }
    calls
}

/// The target and the name in an ID.
fn split(id: &str) -> (&str, &str) {
    match id.split_once("::") {
        Some((target, name)) if target.ends_with(')') || target.starts_with(DOCS) => (target, name),
        // Numbered, because another package has a target with the same name.
        Some((target, name)) if target.contains(") ") => (target, name),
        _ => ("", id),
    }
}

impl Kit for Cargo {
    fn name(&self) -> &'static str {
        "cargo test"
    }

    fn detect(&self, root: &Path) -> bool {
        root.join("Cargo.toml").is_file()
    }

    fn extension(&self) -> &'static str {
        "rs"
    }

    fn list(&self, _: &Project) -> Call {
        // Neither quiet nor terse: only so are the targets and the ends of their lists told.
        Call::new("cargo", ["test", "--", "--list"])
    }

    fn run(&self, _: &Project, picks: &[Pick]) -> Vec<Call> {
        let calls = chosen(picks).into_iter().map(|(targets, names)| {
            let mut args = vec!["test".to_owned(), "--no-fail-fast".to_owned()];
            args.extend(targets);
            if !names.is_empty() {
                args.push("--".into());
                args.extend(names);
            }
            Call {
                program: "cargo".into(),
                args,
            }
        });
        calls.collect()
    }

    fn list_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(List {
            targets: Targets::new(&project.root),
            ..List::default()
        })
    }

    fn run_reader(&self, project: &Project) -> Box<dyn Reader> {
        Box::new(Run {
            targets: Targets::new(&project.root),
            ..Run::default()
        })
    }

    fn line(&self, project: &Project, picks: &[Pick]) -> String {
        let calls = self.run(project, picks).into_iter().map(|call| {
            let args = call.args.into_iter().filter(|arg| arg != "--no-fail-fast");
            let words: Vec<_> = std::iter::once(call.program).chain(args).collect();
            crate::runs::command_line(&words)
        });
        calls.collect::<Vec<_>>().join("\n")
    }

    fn spots(&self, _: &Path, text: &str) -> Vec<Spot> {
        functions(text, |lines, index| {
            // The attributes right above the function, such as #[test] or #[tokio::test].
            let attribute = lines[..index]
                .iter()
                .rev()
                .map(|above| above.trim_start())
                .take_while(|above| above.starts_with("#[") || above.starts_with("///"))
                .any(|above| above.starts_with("#[test]") || above.contains("::test]"));
            let line = lines[index].trim_start();
            line.strip_prefix("fn ")
                .or_else(|| line.strip_prefix("async fn "))
                .filter(|_| attribute)
        })
    }

    /// The target, and then each module. The usual module for tests is left out.
    fn levels<'c>(&self, case: &'c Case) -> Vec<&'c str> {
        let mut levels = vec![case.suite().unwrap_or_default()];
        if levels[0].starts_with(DOCS) {
            levels.push(case.group());
            return levels;
        }
        levels.extend(case.group().split("::"));
        if matches!(levels.last(), Some(&("tests" | "test"))) {
            levels.pop();
        }
        levels
    }

    /// `src/lib.rs (shop)` is `shop · lib`.
    fn suite_label(&self, target: &str) -> String {
        if let Some(name) = target.strip_prefix(DOCS) {
            return format!("{name} · doc");
        }
        let Some((path, rest)) = target.rsplit_once(" (") else {
            return target.to_owned();
        };
        let kind = match path {
            _ if path.ends_with("src/lib.rs") => "lib",
            _ if path.ends_with("src/main.rs") || path.contains("src/bin/") => "bin",
            _ => match path.split('/').next() {
                Some("tests") => "test",
                Some("examples") => "example",
                Some("benches") => "bench",
                _ => path,
            },
        };
        // A number after the name tells packages with the same target apart.
        let (name, number) = rest.split_once(')').unwrap_or((rest, ""));
        format!("{name} · {kind}{number}")
    }

    /// The file of a target; its modules can be anywhere below it.
    fn place<'c>(&self, case: &'c Case) -> Option<&'c str> {
        let target = case.suite()?;
        if target.starts_with(DOCS) {
            return Some(case.group()).filter(|file| !file.is_empty());
        }
        target.rsplit_once(" (").map(|(path, _)| path)
    }

    fn follow(&self, _: &Project, command: &Call, picks: &[Pick]) -> Option<Vec<Call>> {
        if program_name(&command.program) != "cargo" {
            return None;
        }
        let test = subcommand(&command.args)?;
        let end = command.args.iter().position(|arg| arg == "--");
        let (own, tests) = command.args.split_at(end.unwrap_or(command.args.len()));
        let tests = tests.get(1..).unwrap_or_default();
        // Quiet output has only dots, and other formats need the nightly compiler.
        let quiet = |arg: &String| {
            let short = arg.strip_prefix('-').unwrap_or_default();
            let flags = short.chars().all(|flag| matches!(flag, 'q' | 'v'));
            arg == "--quiet" || flags && short.contains('q')
        };
        let pretty = |arg: &String| arg == "--format=pretty";
        let silent = own.iter().chain(tests).any(quiet)
            || has_option(own, &["--no-run", "--help", "-h"])
            || has_option(tests, &["--list", "--help", "-h"])
            || has_option(tests, &["--format"]) && !tests.iter().any(pretty)
            || test > own.len();
        if silent {
            return None;
        }
        if picks.is_empty() {
            return Some(vec![command.clone()]);
        }
        let calls = chosen(picks).into_iter().map(|(targets, names)| {
            let mut args = own.to_vec();
            // Failed tests of one target must not keep those of another from running.
            if !has_option(own, &["--no-fail-fast"]) {
                args.push("--no-fail-fast".into());
            }
            args.extend(targets);
            args.push("--".into());
            args.extend(tests.iter().cloned());
            args.extend(names);
            Call {
                program: command.program.clone(),
                args,
            }
        });
        Some(calls.collect())
    }
}

/// How the target with the tests in the documentation of a crate starts.
const DOCS: &str = "Doc-tests ";

/// A target that Cargo named.
#[derive(Clone, Debug, Default, PartialEq)]
struct Target {
    key: String,
    /// Its program has a `main` of its own and can write no tests at all.
    own_main: bool,
}

/// Which target the next block of tests is of.
#[derive(Default)]
struct Targets {
    errors: Lines,
    /// Those that Cargo named and that have written no tests yet.
    waiting: VecDeque<Target>,
    current: Option<Target>,
    /// How often each name was told. Packages can have targets with the same name.
    seen: HashMap<String, usize>,
    /// The names of targets without the usual `main` for tests.
    own_mains: HashSet<String>,
}

impl Targets {
    fn new(root: &Path) -> Self {
        Self {
            own_mains: own_mains(root),
            ..Self::default()
        }
    }

    /// Reads `Running unittests src/lib.rs (target/debug/deps/shop-0123456789abcdef)`.
    fn name(line: &str) -> Option<(String, &str)> {
        let line = line.trim();
        if let Some(name) = line.strip_prefix(DOCS) {
            return Some((format!("{DOCS}{name}"), ""));
        }
        let rest = line.strip_prefix("Running ")?.strip_suffix(')')?;
        let (path, program) = rest.rsplit_once(" (")?;
        let path = path.strip_prefix("unittests ").unwrap_or(path);
        let (stem, _) = program_name(program).rsplit_once('-')?;
        Some((format!("{} ({stem})", path.replace('\\', "/")), stem))
    }

    /// Takes a line of the standard error. Returns whether it names a target.
    fn line(&mut self, line: &str) -> bool {
        let Some((mut key, stem)) = Self::name(line) else {
            return false;
        };
        let own_main = self.own_mains.contains(stem);
        let seen = self.seen.entry(key.clone()).or_default();
        *seen += 1;
        if *seen > 1 {
            key = format!("{key} {seen}");
        }
        self.waiting.push_back(Target { key, own_main });
        true
    }

    /// Whether it is known yet which target the next block is of.
    fn is_known(&self) -> bool {
        // The documentation of one crate can have several blocks.
        let docs = |target: &Target| target.key.starts_with(DOCS);
        // One with a `main` of its own mostly writes no tests, so the block can be of the next.
        self.waiting.iter().any(|target| !target.own_main)
            || self.waiting.is_empty() && self.current.as_ref().is_some_and(docs)
    }

    /// Goes on to the target of the next block.
    fn advance(&mut self) -> String {
        while self.waiting.len() > 1 && self.waiting[0].own_main {
            self.waiting.pop_front();
        }
        if let Some(next) = self.waiting.pop_front() {
            self.current = Some(next);
        }
        self.current
            .as_ref()
            .map_or_else(String::new, |target| target.key.clone())
    }
}

/// The names of targets with `harness = false` in the project, as the files of their programs
/// have them.
fn own_mains(root: &Path) -> HashSet<String> {
    /// Deeper than packages of a workspace are.
    const DEEPEST: usize = 4;
    let mut names = HashSet::new();
    let mut left = vec![(root.to_path_buf(), 0)];
    while let Some((directory, depth)) = left.pop() {
        if let Ok(text) = std::fs::read_to_string(directory.join("Cargo.toml")) {
            names.extend(own_mains_in(&text));
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        if depth == DEEPEST {
            continue;
        }
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let other = name.starts_with('.')
                || matches!(&*name, "target" | "node_modules" | "vendor" | "src");
            // Not `is_dir` of the path, which would follow links out of the project.
            if !other && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                left.push((entry.path(), depth + 1));
            }
        }
    }
    names
}

fn own_mains_in(manifest: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut table: (Option<String>, bool) = (None, false);
    let mut inside = false;
    // One more heading ends the last table.
    for line in manifest.lines().chain(["["]) {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            if let (Some(name), true) = std::mem::take(&mut table) {
                names.push(name.replace('-', "_"));
            }
            inside = line.starts_with("[[");
        } else if let Some((key, value)) = line.split_once('=').filter(|_| inside) {
            match (key.trim(), value.trim()) {
                ("name", name) => table.0 = Some(name.trim_matches(['"', '\'']).to_owned()),
                ("harness", "false") => table.1 = true,
                _ => {}
            }
        }
    }
    names
}

/// The name as in a list, without what a run adds to it.
fn plain(name: &str) -> &str {
    let name = name.trim();
    [" - should panic", " - compile fail", " - compile"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .unwrap_or(name)
}

fn found(target: &str, name: &str, status: Status) -> Found {
    let (group, short) = if target.starts_with(DOCS) {
        // `src/lib.rs - module::item (line 3)`
        name.split_once(" - ").unwrap_or(("", name))
    } else {
        name.rsplit_once("::").unwrap_or(("", name))
    };
    let title = Title {
        suite: target.to_owned(),
        group: group.to_owned(),
        name: short.to_owned(),
    };
    let id = if target.is_empty() {
        name.to_owned()
    } else {
        format!("{target}::{name}")
    };
    Found {
        title: Some(title),
        ..Found::new(id, status)
    }
}

#[derive(Default)]
struct List {
    targets: Targets,
    output: Lines,
    /// The names of the block that has not ended.
    names: Vec<String>,
    /// Blocks whose target was not named yet.
    held: VecDeque<Vec<String>>,
    found: Vec<Found>,
    said: Said,
}

impl List {
    fn lines(&mut self, stream: Stream, lines: Vec<String>) {
        for line in lines {
            if stream == Stream::Errors {
                self.targets.line(&line);
                self.said.line(&line);
            } else if let Some(name) = line.strip_suffix(": test") {
                self.names.push(name.to_owned());
            } else if line.ends_with(" benchmarks") || line.ends_with(" benchmark") {
                self.held.push_back(std::mem::take(&mut self.names));
            }
        }
        while !self.held.is_empty() && self.targets.is_known() {
            self.release();
        }
    }

    fn release(&mut self) {
        let Some(mut names) = self.held.pop_front() else {
            return;
        };
        let target = self.targets.advance();
        names.sort();
        let tests = names.iter();
        self.found
            .extend(tests.map(|name| found(&target, name, Status::Unknown)));
    }
}

impl Reader for List {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let lines = match stream {
            Stream::Output => self.output.take(text),
            Stream::Errors => self.targets.errors.take(text),
        };
        self.lines(stream, lines);
        Vec::new()
    }

    fn end(mut self: Box<Self>, _: &JobResult) -> Ending {
        let errors = vec![self.targets.errors.rest()];
        self.lines(Stream::Errors, errors);
        let output = vec![self.output.rest()];
        self.lines(Stream::Output, output);
        while !self.held.is_empty() {
            self.release();
        }
        Ending {
            found: self.found,
            said: self.said.text(),
            ..Ending::default()
        }
    }
}

/// Where a line of the standard output is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Part {
    /// Before the tests of a target or after them.
    #[default]
    Between,
    Tests,
    /// What the failed tests printed.
    Failures,
    /// The names of the failed tests, after what they printed.
    Names,
}

#[derive(Default)]
struct Run {
    targets: Targets,
    output: Lines,
    /// Lines whose target was not named yet.
    held: VecDeque<String>,
    part: Part,
    target: String,
    /// How many tests the targets that began said that they run.
    count: usize,
    /// A test whose name was told before its result: with one thread it runs meanwhile.
    open: Option<String>,
    /// The failed test whose text is read, and the text.
    failure: Option<(String, String)>,
    failed: HashMap<String, String>,
    said: Said,
}

fn status(outcome: &str) -> Option<Status> {
    match outcome.trim() {
        "ok" => Some(Status::Passed),
        "FAILED" => Some(Status::Failed),
        outcome if outcome == "ignored" || outcome.starts_with("ignored, ") => {
            Some(Status::Skipped)
        }
        _ => None,
    }
}

/// How many tests the line says that a target runs, when it is the first line of one.
fn announced(line: &str) -> Option<usize> {
    let count = line
        .strip_prefix("running ")
        .and_then(|rest| rest.strip_suffix(" tests").or(rest.strip_suffix(" test")))?;
    let digits = !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| count.parse().ok()).flatten()
}

impl Run {
    fn lines(&mut self, stream: Stream, lines: Vec<String>) -> Vec<Found> {
        let mut results = Vec::new();
        for line in lines {
            self.said.line(&line);
            match stream {
                Stream::Output => self.held.push_back(line),
                Stream::Errors => {
                    self.targets.line(&line);
                }
            }
        }
        while let Some(line) = self.held.front() {
            if self.part == Part::Between && announced(line).is_some() && !self.targets.is_known() {
                break;
            }
            self.next(&mut results);
        }
        results
    }

    fn next(&mut self, results: &mut Vec<Found>) {
        let Some(line) = self.held.pop_front() else {
            return;
        };
        match self.part {
            Part::Between => {
                if let Some(count) = announced(&line) {
                    self.count += count;
                    self.target = self.targets.advance();
                    self.part = Part::Tests;
                }
            }
            Part::Tests => self.test(&line, results),
            Part::Failures => self.told(&line),
            Part::Names => self.result(&line, results),
        }
    }

    fn test(&mut self, line: &str, results: &mut Vec<Found>) {
        let told = line
            .strip_prefix("test ")
            .and_then(|rest| rest.split_once(" ... "));
        if let Some((name, outcome)) = told {
            match status(outcome) {
                Some(status) => {
                    let mut found = found(&self.target, plain(name), status);
                    let reason = outcome.trim().strip_prefix("ignored, ");
                    reason.unwrap_or_default().clone_into(&mut found.output);
                    results.push(found);
                    self.open = None;
                }
                // What the test printed follows its name, and then comes the result.
                None => self.open = Some(plain(name).to_owned()),
            }
        } else if let (Some(name), Some(status)) = (&self.open, status(line)) {
            results.push(found(&self.target, name, status));
            self.open = None;
        } else if line == "failures:" {
            self.part = Part::Failures;
        } else {
            self.result(line, results);
        }
    }

    fn told(&mut self, line: &str) {
        let name = line
            .strip_prefix("---- ")
            .and_then(|rest| rest.strip_suffix(" stdout ----"));
        if let Some(name) = name {
            self.keep();
            self.failure = Some((plain(name).to_owned(), String::new()));
        } else if line == "failures:" {
            self.keep();
            self.part = Part::Names;
        } else if let Some((_, text)) = &mut self.failure
            && text.len() + line.len() < LONGEST
        {
            text.push_str(line);
            text.push('\n');
        }
    }

    fn keep(&mut self) {
        if let Some((name, text)) = self.failure.take() {
            self.failed.insert(name, text.trim().to_owned());
        }
    }

    /// Reads `test result: ok. 2 passed; …; finished in 0.01s`, which ends a target.
    fn result(&mut self, line: &str, results: &mut Vec<Found>) {
        if announced(line).is_some() {
            // The program before it died without a result.
            self.end_target(results);
            self.held.push_front(line.to_owned());
            return;
        }
        let Some(result) = line.strip_prefix("test result: ") else {
            return;
        };
        let time = result
            .rsplit_once("finished in ")
            .and_then(|(_, time)| time.trim().strip_suffix('s')?.parse().ok())
            .and_then(|seconds: f64| Duration::try_from_secs_f64(seconds).ok());
        self.end_target(results);
        if time.is_some() && !self.target.is_empty() {
            results.push(Found {
                scope: Scope::Suite,
                time,
                ..Found::new(self.target.clone(), Status::Unknown)
            });
        }
    }

    fn end_target(&mut self, results: &mut Vec<Found>) {
        self.keep();
        let mut failed: Vec<_> = self.failed.drain().collect();
        failed.sort();
        for (name, output) in failed {
            results.push(Found {
                output,
                ..found(&self.target, &name, Status::Failed)
            });
        }
        self.open = None;
        self.part = Part::Between;
    }
}

impl Reader for Run {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let lines = match stream {
            Stream::Output => self.output.take(text),
            Stream::Errors => self.targets.errors.take(text),
        };
        self.lines(stream, lines)
    }

    /// Grows with every target, as Cargo does not say how many tests all of them have.
    fn count(&self) -> Option<usize> {
        Some(self.count).filter(|count| *count > 0)
    }

    fn end(mut self: Box<Self>, result: &JobResult) -> Ending {
        let errors = vec![self.targets.errors.rest()];
        let mut found = self.lines(Stream::Errors, errors);
        let output = vec![self.output.rest()];
        found.extend(self.lines(Stream::Output, output));
        while !self.held.is_empty() {
            self.next(&mut found);
        }
        // The program of the target died, so no result came after the name.
        if let Some(name) = self.open.take().filter(|_| !result.was_stopped()) {
            found.push(Found {
                output: tail(&self.said.text(), 6000).to_owned(),
                ..self::found(&self.target, &name, Status::Errored)
            });
        }
        self.end_target(&mut found);
        Ending {
            found,
            said: self.said.text(),
            whole: matches!(result, JobResult::Exited(_)),
            ..Ending::default()
        }
    }
}

#[cfg(test)]
mod tests;
