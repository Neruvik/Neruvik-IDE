//! The test explorer: the project's tests as a list, run all, the failed ones or one,
//! with results in the list and as marks in the editor's gutter. Rust (cargo test),
//! Python (pytest) and Go (go test) are supported; other projects are told so.

use crate::{
    App, Context, Path, PathBuf, execution,
    workspace::{self, Job},
};
use neruvik_editor::gutter::{ColorRole, Icon, Mark, Place};
use serde_json::Value;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Runner {
    Cargo,
    Pytest,
    Go,
}

impl Runner {
    pub fn detect(root: &Path) -> Option<Self> {
        if root.join("Cargo.toml").is_file() {
            Some(Self::Cargo)
        } else if root.join("go.mod").is_file() {
            Some(Self::Go)
        } else if [
            "pytest.ini",
            "conftest.py",
            "pyproject.toml",
            "setup.cfg",
            "tox.ini",
        ]
        .iter()
        .any(|file| root.join(file).is_file())
        {
            Some(Self::Pytest)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Cargo => "cargo test",
            Self::Pytest => "pytest",
            Self::Go => "go test",
        }
    }

    fn python() -> &'static str {
        if cfg!(windows) { "python" } else { "python3" }
    }

    /// The command that lists the tests without running them.
    fn list(self, root: &Path) -> Command {
        let mut command = match self {
            Self::Cargo => {
                let mut command = workspace::tool("cargo");
                command.args(["test", "--quiet", "--", "--list", "--format", "terse"]);
                command
            }
            Self::Pytest => {
                let mut command = workspace::tool(Self::python());
                command.args([
                    "-m",
                    "pytest",
                    "--collect-only",
                    "-q",
                    "-p",
                    "no:cacheprovider",
                ]);
                command
            }
            Self::Go => {
                let mut command = workspace::tool("go");
                command.args(["test", "-list", ".*", "./..."]);
                command
            }
        };
        command.current_dir(root);
        command
    }

    /// The command that runs the given tests, or all of them.
    fn run(self, root: &Path, ids: &[String]) -> Command {
        let mut command = match self {
            Self::Cargo => {
                let mut command = workspace::tool("cargo");
                command.args(["test", "--"]);
                if !ids.is_empty() {
                    command.arg("--exact").args(ids);
                }
                command
            }
            Self::Pytest => {
                let mut command = workspace::tool(Self::python());
                command.args(["-m", "pytest", "-q", "-rA", "-p", "no:cacheprovider"]);
                command.args(ids);
                command
            }
            Self::Go => {
                let mut command = workspace::tool("go");
                command.args(["test", "-json"]);
                let (packages, names): (Vec<&str>, Vec<&str>) =
                    ids.iter().filter_map(|id| id.split_once("::")).unzip();
                if names.is_empty() {
                    command.arg("./...");
                } else {
                    command.arg("-run").arg(format!("^({})$", names.join("|")));
                    let mut packages = packages;
                    packages.sort_unstable();
                    packages.dedup();
                    command.args(packages);
                }
                command
            }
        };
        command.current_dir(root);
        command
    }

    /// The command line, for the agent and the person.
    pub fn line(self, ids: &[String]) -> String {
        match self {
            Self::Cargo if ids.is_empty() => "cargo test".into(),
            Self::Cargo => format!("cargo test -- --exact {}", ids.join(" ")),
            Self::Pytest => format!("{} -m pytest {}", Self::python(), ids.join(" ")),
            Self::Go => format!(
                "go test -run '^({})$' ./...",
                ids.iter()
                    .filter_map(|id| id.split_once("::").map(|(_, name)| name))
                    .collect::<Vec<_>>()
                    .join("|")
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Unknown,
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    /// What the runner calls it: `module::name`, `file.py::name`, `package::TestName`.
    pub id: String,
    pub status: Status,
    /// What the test printed when it failed.
    pub output: String,
}

impl Case {
    fn new(id: String) -> Self {
        Self {
            id,
            status: Status::Unknown,
            output: String::new(),
        }
    }

    /// The function's name, the last part of the id.
    pub fn name(&self) -> &str {
        self.id.rsplit("::").next().unwrap_or(&self.id)
    }

    /// The module, file or package, the rest of the id.
    pub fn group(&self) -> &str {
        self.id.rsplit_once("::").map_or("", |(group, _)| group)
    }
}

/// The ids in a runner's list output.
pub fn parse_list(runner: Runner, output: &str) -> Vec<String> {
    let mut ids: Vec<String> = match runner {
        Runner::Cargo => output
            .lines()
            .filter_map(|line| line.strip_suffix(": test"))
            .map(str::to_owned)
            .collect(),
        Runner::Pytest => output
            .lines()
            .map(str::trim)
            .filter(|line| line.contains("::") && !line.contains(' '))
            .map(str::to_owned)
            .collect(),
        Runner::Go => {
            let mut ids = Vec::new();
            let mut names = Vec::new();
            for line in output.lines() {
                let words: Vec<&str> = line.split_whitespace().collect();
                match words.as_slice() {
                    ["ok", package, ..] => {
                        ids.extend(names.drain(..).map(|name| format!("{package}::{name}")));
                    }
                    [name] if name.starts_with("Test") || name.starts_with("Example") => {
                        names.push((*name).to_owned());
                    }
                    _ => {}
                }
            }
            ids
        }
    };
    ids.sort();
    ids.dedup();
    ids
}

/// Results by id from a run's output: the status, and what a failed test printed.
pub fn parse_results(runner: Runner, output: &str) -> Vec<(String, Status, String)> {
    match runner {
        Runner::Cargo => cargo_results(output),
        Runner::Pytest => pytest_results(output),
        Runner::Go => go_results(output),
    }
}

fn cargo_results(output: &str) -> Vec<(String, Status, String)> {
    let mut results: Vec<(String, Status, String)> = output
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("test ")?;
            let (id, outcome) = rest.split_once(" ... ")?;
            let status = match outcome.trim() {
                "ok" => Status::Passed,
                "FAILED" => Status::Failed,
                outcome if outcome.starts_with("ignored") => Status::Skipped,
                _ => return None,
            };
            Some((id.trim().to_owned(), status, String::new()))
        })
        .collect();
    // ---- module::name stdout ---- … up to the next section.
    for (id, status, text) in &mut results {
        if *status != Status::Failed {
            continue;
        }
        let header = format!("---- {id} stdout ----");
        if let Some(start) = output.find(&header) {
            let body = &output[start + header.len()..];
            let end = ["\n---- ", "\nfailures:", "\n\nfailures:"]
                .iter()
                .filter_map(|marker| body.find(marker))
                .min()
                .unwrap_or(body.len());
            *text = body[..end].trim().to_owned();
        }
    }
    results
}

fn pytest_results(output: &str) -> Vec<(String, Status, String)> {
    output
        .lines()
        .filter_map(|line| {
            let (status, rest) = line.split_once(' ')?;
            let status = match status {
                "PASSED" => Status::Passed,
                "FAILED" | "ERROR" => Status::Failed,
                "SKIPPED" | "XFAIL" => Status::Skipped,
                _ => return None,
            };
            let id = rest.split(" - ").next()?.trim();
            // Pytest's own section for the failure, marked with the test's name.
            let name = id.rsplit("::").next().unwrap_or(id);
            let text = (status == Status::Failed)
                .then(|| section(output, &format!(" {name} ")))
                .flatten()
                .unwrap_or_else(|| rest.to_owned());
            Some((id.to_owned(), status, text))
        })
        .collect()
}

/// A pytest failure section: from its `____ name ____` heading to the next heading.
fn section(output: &str, title: &str) -> Option<String> {
    let start = output
        .lines()
        .position(|line| line.starts_with("___") && line.contains(title))?;
    let lines: Vec<&str> = output.lines().skip(start + 1).collect();
    let end = lines
        .iter()
        .position(|line| line.starts_with("___") || line.starts_with("==="))
        .unwrap_or(lines.len());
    Some(lines[..end].join("\n"))
}

fn go_results(output: &str) -> Vec<(String, Status, String)> {
    let mut results: Vec<(String, Status, String)> = Vec::new();
    let mut printed: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for line in output.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (Some(package), Some(test)) = (event["Package"].as_str(), event["Test"].as_str())
        else {
            continue;
        };
        // Subtests belong to their test.
        let test = test.split('/').next().unwrap_or(test);
        let id = format!("{package}::{test}");
        match event["Action"].as_str() {
            Some("output") => printed
                .entry(id)
                .or_default()
                .push_str(event["Output"].as_str().unwrap_or_default()),
            Some(action @ ("pass" | "fail" | "skip")) if event["Test"].as_str() == Some(test) => {
                let status = match action {
                    "pass" => Status::Passed,
                    "fail" => Status::Failed,
                    _ => Status::Skipped,
                };
                results.push((id, status, String::new()));
            }
            _ => {}
        }
    }
    for (id, status, text) in &mut results {
        if *status == Status::Failed {
            *text = printed.remove(id.as_str()).unwrap_or_default();
        }
    }
    results
}

/// The play, pass and fail marks of a file's test functions.
pub fn gutter_marks(app: &crate::App, tab: &crate::Document) -> Vec<Mark> {
    functions(&tab.relative, &tab.text)
        .into_iter()
        .map(|(line, name)| {
            let status = app
                .tests
                .status_of(&tab.relative, &name)
                .unwrap_or_default();
            let (glyph, role) = match status {
                Status::Passed => ("✓", ColorRole::Success),
                Status::Failed => ("✗", ColorRole::Error),
                Status::Running => ("◌", ColorRole::Accent),
                Status::Skipped | Status::Unknown => ("▶", ColorRole::Muted),
            };
            Mark {
                line,
                icon: Icon::Glyph(glyph),
                role,
                place: Place::Edge,
                tooltip: None,
                action: Some(crate::gutter::RUN_TEST),
            }
        })
        .collect()
}

/// Lines of test functions in a file, with their names; for the gutter marks.
pub fn functions(path: &Path, text: &str) -> Vec<(usize, String)> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let name = match extension {
            "rs" => {
                // The attributes right above the function, such as #[test] or #[tokio::test].
                let attribute = lines[..index]
                    .iter()
                    .rev()
                    .map(|above| above.trim_start())
                    .take_while(|above| above.starts_with("#[") || above.starts_with("///"))
                    .any(|above| above.starts_with("#[test]") || above.contains("::test]"));
                trimmed
                    .strip_prefix("fn ")
                    .or_else(|| trimmed.strip_prefix("async fn "))
                    .filter(|_| attribute)
            }
            "py" => trimmed
                .strip_prefix("def ")
                .or_else(|| trimmed.strip_prefix("async def "))
                .filter(|rest| rest.starts_with("test")),
            "go" => trimmed
                .strip_prefix("func ")
                .filter(|rest| rest.starts_with("Test")),
            _ => None,
        };
        if let Some(rest) = name {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                found.push((index, name));
            }
        }
    }
    found
}

/// The explorer's state.
#[derive(Default)]
pub struct Explorer {
    pub runner: Option<Runner>,
    pub cases: Vec<Case>,
    pub filter: String,
    /// Listing or running, with the output so far.
    job: Option<Job>,
    work: Option<Work>,
    log: String,
    pub error: Option<String>,
    pub loaded: bool,
}

enum Work {
    List(Option<TestTarget>),
    Run(Vec<String>),
}

struct TestTarget {
    path: PathBuf,
    name: String,
}

impl Explorer {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let count = |status| {
            self.cases
                .iter()
                .filter(|case| case.status == status)
                .count()
        };
        (
            count(Status::Passed),
            count(Status::Failed),
            count(Status::Skipped),
        )
    }

    /// The status of a test function in a file, by its name.
    pub fn status_of(&self, path: &Path, name: &str) -> Option<Status> {
        self.case_for(path, name).map(|case| case.status)
    }

    fn case_for(&self, path: &Path, name: &str) -> Option<&Case> {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let mut matching = self.cases.iter().filter(|case| case.name() == name);
        let first = matching.next()?;
        std::iter::once(first)
            .chain(matching)
            .find(|case| case.group().contains(stem))
            .or(Some(first))
    }
}

impl App {
    /// List the project's tests.
    pub(super) fn discover_tests(&mut self, ctx: &Context) {
        self.discover_test_cases(None, ctx);
    }

    fn discover_test_cases(&mut self, target: Option<TestTarget>, ctx: &Context) {
        match &mut self.tests.work {
            Some(Work::List(pending)) => {
                if target.is_some() {
                    *pending = target;
                }
                return;
            }
            Some(Work::Run(_)) => {
                self.status = t!("testing.already_running").into_owned();
                return;
            }
            None => {}
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.tests.loaded = true;
        let Some(runner) = Runner::detect(&root) else {
            self.tests.runner = None;
            self.tests.error = Some(t!("testing.error.no_runner").into_owned());
            return;
        };
        self.tests.runner = Some(runner);
        self.tests.error = None;
        self.start_tests(runner.list(&root), Work::List(target), ctx);
    }

    /// Run these tests, or all of them when `ids` is empty.
    pub(super) fn run_tests(&mut self, ids: Vec<String>, ctx: &Context) {
        let (Some(root), Some(runner)) = (
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
            self.tests.runner,
        ) else {
            return;
        };
        if self.tests.busy() {
            self.status = t!("testing.already_running").into_owned();
            return;
        }
        for case in &mut self.tests.cases {
            if ids.is_empty() || ids.contains(&case.id) {
                case.status = Status::Running;
            }
        }
        self.start_tests(runner.run(&root, &ids), Work::Run(ids), ctx);
    }

    fn start_tests(&mut self, command: Command, work: Work, ctx: &Context) {
        self.tests.log.clear();
        self.tests.error = None;
        self.tests.job = Some(workspace::run_steps(vec![(None, command)], None, ctx));
        self.tests.work = Some(work);
    }

    pub(super) fn stop_tests(&mut self) {
        self.tests.job = None;
        self.tests.work = None;
        for case in &mut self.tests.cases {
            if case.status == Status::Running {
                case.status = Status::Unknown;
            }
        }
    }

    pub(super) fn poll_tests(&mut self, ctx: &Context) {
        let Some(status) = execution::poll_job(&mut self.tests.job, &mut self.tests.log) else {
            return;
        };
        let (Some(work), Some(runner)) = (self.tests.work.take(), self.tests.runner) else {
            return;
        };
        let output = std::mem::take(&mut self.tests.log);
        match work {
            Work::List(target) => {
                let ids = parse_list(runner, &output);
                if ids.is_empty() {
                    self.tests.error = Some(
                        t!(
                            "testing.error.no_tests",
                            runner = runner.name(),
                            status = status,
                            output = tail(&output, 1500)
                        )
                        .into_owned(),
                    );
                }
                self.tests.cases = ids.into_iter().map(Case::new).collect();
                if let Some(target) = target
                    && !self.run_discovered_test(&target, ctx)
                {
                    self.status = t!("testing.unknown_test", name = target.name).into_owned();
                }
            }
            Work::Run(ids) => {
                let results = parse_results(runner, &output);
                for (id, status, text) in results {
                    match self.tests.cases.iter_mut().find(|case| case.id == id) {
                        Some(case) => {
                            case.status = status;
                            case.output = text;
                        }
                        None => self.tests.cases.push(Case {
                            id,
                            status,
                            output: text,
                        }),
                    }
                }
                let mut missing = false;
                for case in &mut self.tests.cases {
                    if case.status == Status::Running {
                        case.status = Status::Unknown;
                        missing = true;
                    }
                }
                if missing && !status.success() {
                    // A build error, not a test: the person sees what the runner said.
                    self.tests.error = Some(
                        t!(
                            "testing.error.not_run",
                            command = runner.line(&ids),
                            status = status,
                            output = tail(&output, 3000)
                        )
                        .into_owned(),
                    );
                }
                self.status = {
                    let (passed, failed, _) = self.tests.counts();
                    t!("testing.summary", passed = passed, failed = failed).into_owned()
                };
            }
        }
    }

    /// The test whose gutter mark was clicked in the active tab.
    pub(super) fn run_test_at(&mut self, line: usize, ctx: &Context) {
        let Some(tab) = self.active.map(|index| &self.tabs[index]) else {
            return;
        };
        let Some((_, name)) = functions(&tab.relative, &tab.text)
            .into_iter()
            .find(|(found, _)| *found == line)
        else {
            return;
        };
        let target = TestTarget {
            path: tab.relative.clone(),
            name,
        };
        self.dock = Some(crate::Dock::Tests);
        if matches!(self.tests.work, Some(Work::List(_))) || !self.run_discovered_test(&target, ctx)
        {
            self.discover_test_cases(Some(target), ctx);
        }
    }

    fn run_discovered_test(&mut self, target: &TestTarget, ctx: &Context) -> bool {
        let Some(case) = self.tests.case_for(&target.path, &target.name) else {
            return false;
        };
        self.run_tests(vec![case.id.clone()], ctx);
        true
    }

    /// The agent fixes the code so the failed test passes, in the Execute mode.
    pub(super) fn fix_test(&mut self, id: &str, ctx: &Context) {
        let (Some(case), Some(runner)) = (
            self.tests.cases.iter().find(|case| case.id == id),
            self.tests.runner,
        ) else {
            return;
        };
        let request = format!(
            "The test `{}` fails. Fix the code so that it passes; change the test itself only when it is clearly wrong. \
Check the result with the command `{}`.\n\nWhat the test printed:\n```\n{}\n```",
            case.id,
            runner.line(std::slice::from_ref(&case.id)),
            tail(&case.output, 6000)
        );
        let label = t!("testing.fix_label", name = case.name()).into_owned();
        let _ = self.start_work(label, &request, crate::agent::Followup::ShowAgent, ctx);
    }

    /// Open the file and line of a test, found by its name in the project's files.
    pub(super) fn open_test(&mut self, id: &str) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root().to_path_buf();
        let case = Case::new(id.to_owned());
        let name = case.name().to_owned();
        let group = case.group().replace("::", "/");
        let mut candidates: Vec<&PathBuf> = workspace
            .files
            .iter()
            .filter(|path| {
                matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("rs" | "py" | "go")
                )
            })
            .collect();
        // Files whose path matches the module or file of the test first.
        candidates.sort_by_key(|path| {
            let text = path.to_string_lossy().replace('\\', "/");
            !(group
                .split('/')
                .any(|part| !part.is_empty() && text.contains(part)))
        });
        for path in candidates {
            let full = if path.is_absolute() {
                path.clone()
            } else {
                root.join(path)
            };
            let Ok(text) = std::fs::read_to_string(&full) else {
                continue;
            };
            if let Some((line, _)) = functions(&full, &text)
                .into_iter()
                .find(|(_, found)| *found == name)
            {
                let path = path.clone();
                self.open_at(&path, crate::language::Position { line, character: 0 });
                return;
            }
        }
        self.status = t!("testing.function_not_found", name = name).into_owned();
    }
}

fn tail(text: &str, limit: usize) -> &str {
    let mut start = text.len().saturating_sub(limit);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_lists_and_results_are_read() {
        let list = "calc::tests::adds: test\ncalc::tests::subtracts: test\nbench_x: benchmark\n";
        assert_eq!(
            parse_list(Runner::Cargo, list),
            ["calc::tests::adds", "calc::tests::subtracts"]
        );
        let run = "running 3 tests\ntest calc::tests::adds ... ok\ntest calc::tests::subtracts ... FAILED\ntest slow ... ignored, takes long\n\nfailures:\n\n---- calc::tests::subtracts stdout ----\nassertion `left == right` failed\n  left: 1\n right: 2\n\nfailures:\n    calc::tests::subtracts\n";
        let results = parse_results(Runner::Cargo, run);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].1, Status::Passed);
        assert_eq!(results[1].1, Status::Failed);
        assert!(results[1].2.contains("left: 1"), "{}", results[1].2);
        assert_eq!(results[2].1, Status::Skipped);
    }

    #[test]
    fn pytest_lists_and_results_are_read() {
        let list = "tests/test_calc.py::test_add\ntests/test_calc.py::test_sub\n\n2 tests collected in 0.01s\n";
        assert_eq!(parse_list(Runner::Pytest, list).len(), 2);
        let run = "F.\n=================================== FAILURES ===================================\n___________________________________ test_sub ___________________________________\n\n    def test_sub():\n>       assert sub(3, 1) == 2\nE       assert 4 == 2\n\ntests/test_calc.py:6: AssertionError\n=========================== short test summary info ============================\nPASSED tests/test_calc.py::test_add\nFAILED tests/test_calc.py::test_sub - assert 4 == 2\n";
        let results = parse_results(Runner::Pytest, run);
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0],
            (
                "tests/test_calc.py::test_add".into(),
                Status::Passed,
                "tests/test_calc.py::test_add".into()
            )
        );
        assert_eq!(results[1].1, Status::Failed);
        assert!(results[1].2.contains("assert 4 == 2"));
    }

    #[test]
    fn go_lists_and_json_results_are_read() {
        let list = "TestAdd\nTestSub\nok  \texample.com/calc\t0.002s\nTestOther\nok  \texample.com/other\t0.001s\n";
        assert_eq!(
            parse_list(Runner::Go, list),
            [
                "example.com/calc::TestAdd",
                "example.com/calc::TestSub",
                "example.com/other::TestOther"
            ]
        );
        let run = concat!(
            r#"{"Action":"run","Package":"example.com/calc","Test":"TestSub"}"#,
            "\n",
            r#"{"Action":"output","Package":"example.com/calc","Test":"TestSub","Output":"calc_test.go:9: got 4\n"}"#,
            "\n",
            r#"{"Action":"fail","Package":"example.com/calc","Test":"TestSub"}"#,
            "\n",
            r#"{"Action":"pass","Package":"example.com/calc","Test":"TestAdd"}"#,
            "\n",
            r#"{"Action":"fail","Package":"example.com/calc"}"#,
            "\n",
        );
        let results = parse_results(Runner::Go, run);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].1, Status::Failed);
        assert!(results[0].2.contains("got 4"));
        assert_eq!(results[1].1, Status::Passed);
    }

    #[test]
    fn test_functions_are_found_for_the_gutter() {
        let rust = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {}\n    fn helper() {}\n    #[tokio::test]\n    async fn waits() {}\n}\n";
        assert_eq!(
            functions(Path::new("src/calc.rs"), rust),
            [(3, "adds".to_owned()), (6, "waits".to_owned())]
        );
        let python = "def helper():\n    pass\ndef test_add():\n    pass\n";
        assert_eq!(
            functions(Path::new("t.py"), python),
            [(2, "test_add".to_owned())]
        );
        let go = "func TestAdd(t *testing.T) {}\nfunc add() {}\n";
        assert_eq!(
            functions(Path::new("a_test.go"), go),
            [(0, "TestAdd".to_owned())]
        );
    }

    #[test]
    fn statuses_prefer_the_test_in_the_same_file() {
        let explorer = Explorer {
            cases: vec![
                Case {
                    id: "other::tests::adds".into(),
                    status: Status::Failed,
                    output: String::new(),
                },
                Case {
                    id: "calc::tests::adds".into(),
                    status: Status::Passed,
                    output: String::new(),
                },
            ],
            ..Explorer::default()
        };
        assert_eq!(
            explorer.status_of(Path::new("src/calc.rs"), "adds"),
            Some(Status::Passed)
        );
        assert_eq!(explorer.status_of(Path::new("src/x.rs"), "nope"), None);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::{
        fs, io,
        time::{Duration, Instant},
    };

    fn settle(app: &mut App, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while app.tests.busy() && Instant::now() < deadline {
            app.poll_tests(ctx);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "uruchamia cargo test w nowym projekcie"]
    fn cargo_tests_are_listed_run_and_marked() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir_all(root.join("src"))?;
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )?;
        let path = Path::new("src/lib.rs");
        let source = "pub fn add(a: i32, b: i32) -> i32 { a - b }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn zero() { assert_eq!(super::add(0, 0), 0); }\n    #[test]\n    fn adds() { assert_eq!(super::add(2, 2), 4); }\n}\n";
        fs::write(root.join(path), source)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_tab(path);
        let line = source
            .lines()
            .position(|line| line.contains("fn zero()"))
            .expect("the test function in the fixture");
        app.run_test_at(line, &ctx);
        settle(&mut app, &ctx);
        let ids: Vec<&str> = app
            .tests
            .cases
            .iter()
            .map(|case| case.id.as_str())
            .collect();
        assert_eq!(ids, ["tests::adds", "tests::zero"], "{:?}", app.tests.error);
        assert_eq!(app.tests.cases[0].status, Status::Unknown);
        assert_eq!(app.tests.cases[1].status, Status::Passed);
        app.run_tests(Vec::new(), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.tests.counts(), (1, 1, 0), "{:?}", app.tests.error);
        let failed = &app.tests.cases[0];
        assert_eq!(failed.status, Status::Failed);
        assert!(failed.output.contains("left: 0"), "{}", failed.output);
        // One test alone; the other keeps its result.
        app.run_tests(vec!["tests::zero".into()], &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.tests.cases[1].status, Status::Passed);
        assert_eq!(app.tests.cases[0].status, Status::Failed);
        assert_eq!(
            app.tests.status_of(Path::new("src/lib.rs"), "adds"),
            Some(Status::Failed)
        );
        Ok(())
    }
}
