//! Python: pytest, whose lines come while the tests run.
//!
//! With `-v` it writes the name of each test when the test starts, and its result behind the
//! name. The tests of a `parametrize` are the data sets of their function.

use super::runner::{
    Call, Ending, Kit, Lines, Pick, Project, Reader, Said, Spot, Stream, functions, has_option,
    program_name,
};
use super::{Case, Found, Status, tail};
use crate::workspace::JobResult;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Duration;

pub(crate) struct Pytest;

/// More text than one test can say anything useful with.
const LONGEST: usize = 256 * 1024;

/// The files in which a project can have options for pytest.
const SETTINGS: [&str; 6] = [
    "pytest.ini",
    ".pytest.ini",
    "pyproject.toml",
    "pytest.toml",
    "tox.ini",
    "setup.cfg",
];

fn python() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}

/// The names of the tests for a command line.
fn names(picks: &[Pick]) -> impl Iterator<Item = String> {
    picks.iter().map(|pick| {
        let set = pick.set.as_deref().unwrap_or_default();
        format!("{}{set}", pick.id)
    })
}

/// Splits `tests/test_a.py::test_b[x y]` into the function and the values.
fn split(name: &str) -> (&str, Option<String>) {
    match name.split_once('[') {
        Some((id, _)) if name.ends_with(']') => (id, Some(name[id.len()..].to_owned())),
        _ => (name, None),
    }
}

/// How much `-v` is left when each `-q` takes one away.
fn verbosity(words: &[&str]) -> isize {
    let count = |arg: &str| -> isize {
        match arg {
            "--verbose" => 1,
            "--quiet" => -1,
            _ if arg.starts_with("--") => 0,
            _ => arg.strip_prefix('-').map_or(0, |flags| {
                // `-ra` is one option with a value, and `-vx` are two.
                let flags = flags.chars().take_while(|flag| "vqxsl".contains(*flag));
                flags
                    .map(|flag| match flag {
                        'v' => 1,
                        'q' => -1,
                        _ => 0,
                    })
                    .sum()
            }),
        }
    };
    words.iter().map(|word| count(word)).sum()
}

/// The verbosity that the settings of the project ask for.
fn verbosity_of_settings(root: &Path) -> isize {
    let texts = SETTINGS
        .iter()
        .filter_map(|file| std::fs::read_to_string(root.join(file)).ok());
    for text in texts {
        let mut lines = text.lines();
        let options = lines.find_map(|line| {
            let rest = line.trim_start().strip_prefix("addopts")?;
            rest.trim_start().strip_prefix('=')
        });
        if let Some(options) = options {
            let words = options.split(|c: char| c.is_whitespace() || "\"'[],".contains(c));
            return verbosity(&words.collect::<Vec<_>>());
        }
    }
    0
}

/// The position of the word after which the options of pytest start.
fn start(command: &Call) -> Option<usize> {
    let is_pytest = |word: &str| matches!(program_name(word), "pytest" | "py.test");
    let is_python = |word: &str| {
        let version = program_name(word).strip_prefix("python");
        version.is_some_and(|version| version.chars().all(|c| c.is_ascii_digit() || c == '.'))
    };
    let mut words = std::iter::once(command.program.as_str())
        .chain(command.args.iter().map(String::as_str))
        .enumerate()
        .peekable();
    let (_, first) = words.next()?;
    let (mut at, mut word) = (0, first);
    // Programs that run another one in the environment of the project.
    if matches!(program_name(first), "uv" | "poetry" | "pipenv" | "pdm") {
        words.next().filter(|(_, word)| *word == "run")?;
        (at, word) = words.next()?;
    }
    if is_pytest(word) {
        return Some(at);
    }
    if !is_python(word) {
        return None;
    }
    // Options of Python that take no value can stand before `-m`.
    let (at, _) = words.find(|(_, word)| *word == "-m" || !word.starts_with('-'))?;
    let module = command
        .args
        .get(at)
        .filter(|_| command.args[at - 1] == "-m")?;
    matches!(module.as_str(), "pytest" | "py.test").then_some(at + 1)
}

/// Leaves out the files and tests that were named, for a run that names its own.
fn without_paths(root: &Path, args: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for arg in args {
        let after_option = kept.last().is_some_and(|last| {
            let alone = [
                "--lf",
                "--ff",
                "--nf",
                "--sw",
                "--showlocals",
                "--exitfirst",
                "--verbose",
                "--quiet",
                "--last-failed",
                "--failed-first",
                "--strict-markers",
                "--no-header",
                "--no-summary",
                "--strict-config",
                "--pdb",
                "--cache-clear",
                "--no-cov",
            ];
            let flags = last.strip_prefix('-').unwrap_or_default();
            let short = !flags.is_empty() && flags.chars().all(|flag| "vqxsl".contains(flag));
            last.starts_with('-') && !last.contains('=') && !short && !alone.contains(&&**last)
        });
        let path = arg.split("::").next().unwrap_or(arg);
        if arg.starts_with('-') || after_option || !root.join(path).exists() {
            kept.push(arg.clone());
        }
    }
    kept
}

impl Kit for Pytest {
    fn name(&self) -> &'static str {
        "pytest"
    }

    fn detect(&self, root: &Path) -> bool {
        [
            "pytest.ini",
            "conftest.py",
            "pyproject.toml",
            "setup.cfg",
            "tox.ini",
        ]
        .iter()
        .any(|file| root.join(file).is_file())
    }

    fn extension(&self) -> &'static str {
        "py"
    }

    fn list(&self, _: &Project) -> Call {
        let args = ["-m", "pytest", "--collect-only", "-q", "-p"];
        Call::new(python(), args.into_iter().chain(["no:cacheprovider"]))
    }

    fn run(&self, _: &Project, picks: &[Pick]) -> Vec<Call> {
        // Twice, because the settings of a project often have `-q`.
        let args = ["-m", "pytest", "-vv", "-rfE", "--durations=0", "--color=no"];
        let args = args.into_iter().chain(["-p", "no:cacheprovider"]);
        let mut call = Call::new(python(), args);
        call.args.extend(names(picks));
        vec![call]
    }

    fn list_reader(&self, _: &Project) -> Box<dyn Reader> {
        Box::new(List::default())
    }

    fn run_reader(&self, _: &Project) -> Box<dyn Reader> {
        Box::new(Run::default())
    }

    fn line(&self, _: &Project, picks: &[Pick]) -> String {
        let start = [python(), "-m", "pytest"].map(str::to_owned);
        let words: Vec<_> = start.into_iter().chain(names(picks)).collect();
        crate::runs::command_line(&words)
    }

    fn spots(&self, _: &Path, text: &str) -> Vec<Spot> {
        functions(text, |lines, index| {
            let line = lines[index].trim_start();
            line.strip_prefix("def ")
                .or_else(|| line.strip_prefix("async def "))
                .filter(|rest| rest.starts_with("test"))
        })
    }

    /// The file, and then the class.
    fn levels<'c>(&self, case: &'c Case) -> Vec<&'c str> {
        let (file, class) = case.group().split_once("::").unwrap_or((case.group(), ""));
        vec![file, class]
    }

    fn place<'c>(&self, case: &'c Case) -> Option<&'c str> {
        case.id.split("::").next()
    }

    fn follow(&self, project: &Project, command: &Call, picks: &[Pick]) -> Option<Vec<Call>> {
        let start = start(command)?;
        let (before, own) = command.args.split_at(start);
        let silent = [
            "--collect-only",
            "--co",
            "--help",
            "-h",
            "--version",
            "-V",
            "--fixtures",
            "--markers",
        ];
        if has_option(own, &silent) {
            return None;
        }
        let words: Vec<_> = own.iter().map(String::as_str).collect();
        let missing = 1 - verbosity(&words) - verbosity_of_settings(&project.root);
        let more = usize::try_from(missing).unwrap_or(0);
        let mut args = before.to_vec();
        if more > 0 {
            args.push(format!("-{}", "v".repeat(more)));
        }
        if picks.is_empty() {
            args.extend(own.iter().cloned());
        } else {
            args.extend(without_paths(&project.root, own));
            args.extend(names(picks));
        }
        Some(vec![Call {
            program: command.program.clone(),
            args,
        }])
    }
}

#[derive(Default)]
struct List {
    lines: Lines,
    found: Vec<Found>,
    said: Said,
}

impl List {
    fn line(&mut self, line: &str) {
        self.said.line(line);
        let line = line.trim();
        let (id, _) = split(line);
        if id.contains("::") && !id.contains(' ') {
            self.found.push(found(line, Status::Unknown));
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
        Ending {
            found: self.found,
            said: self.said.text(),
            ..Ending::default()
        }
    }
}

fn found(name: &str, status: Status) -> Found {
    let (id, set) = split(name);
    Found {
        set,
        ..Found::new(id, status)
    }
}

/// What a word behind the name of a test says.
fn status(word: &str) -> Option<Status> {
    Some(match word {
        "PASSED" | "XPASS" => Status::Passed,
        "FAILED" => Status::Failed,
        "ERROR" => Status::Errored,
        "SKIPPED" | "XFAIL" => Status::Skipped,
        _ => return None,
    })
}

/// Reads `PASSED [ 50%]` or `SKIPPED (reason) [ 66%]`: the status and the reason.
fn outcome(text: &str) -> Option<(Status, &str)> {
    let text = text.trim();
    let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
    let rest = rest.trim();
    let reason = rest.rsplit_once('[').map_or(rest, |(reason, _)| reason);
    if !rest.is_empty() && !rest.starts_with(['(', '[']) {
        return None;
    }
    let reason = reason.trim().strip_prefix('(');
    let reason = reason.and_then(|reason| reason.strip_suffix(')'));
    Some((status(word)?, reason.unwrap_or_default()))
}

/// The name of the test with which a line starts, and what follows it.
fn named(line: &str) -> Option<(&str, &str)> {
    let start = line.find("::")?;
    if line[..start].contains([' ', '[']) || line.starts_with("::") {
        return None;
    }
    // A space inside the brackets belongs to the values.
    let mut depth = 0_usize;
    let end = line.char_indices().find(|(_, c)| {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        *c == ' ' && depth == 0
    });
    let (name, rest) = line.split_at(end.map_or(line.len(), |(end, _)| end));
    // The test is inherited from a class in another file.
    let rest = match rest.trim_start().strip_prefix("<- ") {
        Some(inherited) => inherited.split_once(' ').map_or("", |(_, rest)| rest),
        None => rest,
    };
    Some((name, rest.trim_start()))
}

/// Reads a line of `pytest-xdist`: `[gw0] [ 50%] PASSED tests/test_a.py::test_b`.
fn from_worker(line: &str) -> Option<(&str, Status)> {
    let (_, rest) = line.strip_prefix("[gw")?.split_once("] ")?;
    let rest = match rest.strip_prefix('[') {
        Some(rest) => rest.split_once("] ")?.1,
        None => rest,
    };
    let (word, name) = rest.split_once(' ')?;
    Some((name.trim(), status(word)?))
}

/// The text in the middle of a heading such as `=== FAILURES ===`.
fn heading(line: &str, edge: char) -> Option<&str> {
    let inner = line.strip_prefix(edge)?.strip_suffix(edge)?;
    let inner = inner.trim_matches(edge);
    let text = inner.strip_prefix(' ')?.strip_suffix(' ')?;
    (!text.is_empty()).then_some(text)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Part {
    #[default]
    Progress,
    /// The texts of failures or errors.
    Texts,
    Durations,
    Summary,
    Other,
}

#[derive(Default)]
struct Run {
    output: Lines,
    errors: Lines,
    part: Part,
    count: Option<usize>,
    /// The test that runs, whose result has not come.
    current: Option<String>,
    told: HashMap<String, Found>,
    /// The failed tests that wait for their text, by the heading that it has.
    failed: HashMap<String, VecDeque<String>>,
    /// The heading of the text that is read, and the text.
    text: Option<(String, String)>,
    /// Files that could not be read, so that their tests are not known.
    problems: Vec<String>,
    said: Said,
}

impl Run {
    fn tell(&mut self, name: &str, status: Status, output: &str, results: &mut Vec<Found>) {
        self.current = None;
        let mut found = found(name, status);
        output.clone_into(&mut found.output);
        // Classes are written with a dot there, and files are not named.
        if status.is_failure()
            && let Some((_, name_there)) = name.split_once("::")
        {
            let waiting = self.failed.entry(name_there.replace("::", "."));
            let waiting = waiting.or_default();
            if waiting.back().is_none_or(|last| last != name) {
                waiting.push_back(name.to_owned());
            }
        }
        self.told.insert(name.to_owned(), found.clone());
        results.push(found);
    }

    fn line(&mut self, line: &str, results: &mut Vec<Found>) {
        self.said.line(line);
        if let Some(title) = heading(line, '=') {
            self.keep(results);
            self.part = match title {
                "FAILURES" | "ERRORS" => Part::Texts,
                "short test summary info" => Part::Summary,
                _ if title.contains("slowest") && title.contains("durations") => Part::Durations,
                "test session starts" => Part::Progress,
                _ => Part::Other,
            };
            return;
        }
        match self.part {
            Part::Progress => self.progress(line, results),
            Part::Texts => {
                if let Some(title) = heading(line, '_') {
                    self.keep(results);
                    self.text = Some((title.to_owned(), String::new()));
                } else if let Some((_, text)) = &mut self.text
                    && text.len() + line.len() < LONGEST
                {
                    text.push_str(line);
                    text.push('\n');
                }
            }
            Part::Durations => self.duration(line, results),
            Part::Summary => self.summary(line, results),
            Part::Other => {}
        }
    }

    fn progress(&mut self, line: &str, results: &mut Vec<Found>) {
        if let Some((_, counts)) = line.split_once("collected ") {
            // `9 items / 2 deselected / 7 selected`
            let chosen = counts.split(" / ").find(|part| part.ends_with(" selected"));
            let count = chosen.unwrap_or(counts).split(' ').next();
            self.count = count.and_then(|count| count.parse().ok()).or(self.count);
        }
        if let Some((name, status)) = from_worker(line) {
            self.tell(name, status, "", results);
        } else if let Some((name, rest)) = named(line) {
            match outcome(rest) {
                Some((status, reason)) => {
                    let known = self.told.get(name).map(|found| found.status);
                    // It can fail and then have an error in its teardown.
                    let status = known.filter(|_| status == Status::Passed).unwrap_or(status);
                    self.tell(name, status, reason, results);
                }
                None => self.begin(name, results),
            }
        } else if let Some(name) = self.current.clone() {
            // With `-s` its result comes after what it printed.
            let end = line.rsplit_once(' ').map_or(line, |(_, end)| end);
            if let Some((status, reason)) = outcome(line).or_else(|| outcome(end)) {
                self.tell(&name, status, reason, results);
            }
        }
    }

    fn begin(&mut self, name: &str, results: &mut Vec<Found>) {
        if self.current.as_deref() != Some(name) && !self.told.contains_key(name) {
            self.current = Some(name.to_owned());
            results.push(found(name, Status::Running));
        }
    }

    /// Gives the text that was read to its test.
    fn keep(&mut self, results: &mut Vec<Found>) {
        let Some((title, text)) = self.text.take() else {
            return;
        };
        let text = text.trim();
        if let Some(file) = title.strip_prefix("ERROR collecting ") {
            self.problems.push(format!("{file}\n{text}"));
            return;
        }
        let title = ["ERROR at setup of ", "ERROR at teardown of "]
            .iter()
            .find_map(|start| title.strip_prefix(start))
            .unwrap_or(&title);
        // Tests with the same name in two files come in the order in which they ran. One that
        // failed and then had an error has two texts.
        let Some(waiting) = self.failed.get_mut(title) else {
            return;
        };
        let name = if waiting.len() > 1 {
            waiting.pop_front()
        } else {
            waiting.front().cloned()
        };
        let Some(name) = name else {
            return;
        };
        if let Some(found) = self.told.get_mut(&name) {
            if !found.output.is_empty() {
                found.output.push_str("\n\n");
            }
            found.output.push_str(text);
            results.push(found.clone());
        }
    }

    /// Reads `0.02s call     tests/test_a.py::test_b`. The parts of a test are added up.
    fn duration(&mut self, line: &str, results: &mut Vec<Found>) {
        let Some((time, rest)) = line.trim().split_once("s ") else {
            return;
        };
        let part = ["setup ", "call ", "teardown "];
        let name = part
            .iter()
            .find_map(|part| rest.trim_start().strip_prefix(part))
            .map(str::trim);
        let time = time.trim().parse().ok();
        let time = time.and_then(|time: f64| Duration::try_from_secs_f64(time).ok());
        if let (Some(name), Some(time)) = (name, time)
            && let Some(found) = self.told.get_mut(name)
        {
            found.time = Some(found.time.unwrap_or_default() + time);
            results.push(found.clone());
        }
    }

    /// Reads `FAILED tests/test_a.py::test_b - message`, for tests of which nothing else came.
    fn summary(&mut self, line: &str, results: &mut Vec<Found>) {
        let Some((word, rest)) = line.split_once(' ') else {
            return;
        };
        let Some(status) = status(word) else {
            return;
        };
        if let Some((name, message)) = named(rest)
            && !self.told.contains_key(name)
        {
            let message = message.trim_start_matches("- ");
            self.tell(name, status, message, results);
        }
    }
}

impl Reader for Run {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let mut results = Vec::new();
        if stream == Stream::Errors {
            for line in self.errors.take(text) {
                self.said.line(&line);
            }
            return results;
        }
        for line in self.output.take(text) {
            self.line(&line, &mut results);
        }
        // The name stands there while the test runs.
        if self.part == Part::Progress
            && let Some((name, _)) = named(self.output.open()).filter(|(_, rest)| rest.is_empty())
            && self.output.open().ends_with(' ')
            && (!name.contains('[') || name.ends_with(']'))
        {
            let name = name.to_owned();
            self.begin(&name, &mut results);
        }
        results
    }

    fn end(mut self: Box<Self>, result: &JobResult) -> Ending {
        let mut found = Vec::new();
        let rest = self.output.rest();
        self.line(&rest, &mut found);
        self.keep(&mut found);
        let rest = self.errors.rest();
        self.said.line(&rest);
        if let Some(name) = self.current.take().filter(|_| !result.was_stopped()) {
            let output = tail(&self.said.text(), 6000).to_owned();
            self.tell(&name, Status::Errored, &output, &mut found);
        }
        let problems = self.problems.join("\n\n");
        Ending {
            found,
            problem: (!problems.is_empty()).then(|| {
                let output = tail(&problems, 6000);
                t!("testing.pytest.uncollected", output = output).into_owned()
            }),
            said: self.said.text(),
            whole: matches!(result, JobResult::Exited(_)),
            ..Ending::default()
        }
    }

    fn count(&self) -> Option<usize> {
        self.count
    }
}

#[cfg(test)]
mod tests;
