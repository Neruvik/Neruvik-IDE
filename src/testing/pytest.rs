//! Python: pytest.

use super::runner::{Call, Kit, Pick, Project, Reader, Spot, Whole, functions};
use super::{Found, Status, ids_of, sorted};
use std::path::Path;

pub(crate) struct Pytest;

fn python() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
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
        let args = ["-m", "pytest", "-q", "-rA", "-p", "no:cacheprovider"];
        let args = args.into_iter().chain(ids_of(picks));
        vec![Call::new(python(), args)]
    }

    fn list_reader(&self, _: &Project) -> Box<dyn Reader> {
        Whole::boxed(listed)
    }

    fn run_reader(&self, _: &Project) -> Box<dyn Reader> {
        Whole::boxed(results)
    }

    fn line(&self, _: &Project, picks: &[Pick]) -> String {
        let ids: Vec<_> = ids_of(picks).collect();
        format!("{} -m pytest {}", python(), ids.join(" "))
    }

    fn spots(&self, _: &Path, text: &str) -> Vec<Spot> {
        functions(text, |lines, index| {
            let line = lines[index].trim_start();
            line.strip_prefix("def ")
                .or_else(|| line.strip_prefix("async def "))
                .filter(|rest| rest.starts_with("test"))
        })
    }
}

fn listed(output: &str) -> Vec<Found> {
    let ids = output
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("::") && !line.contains(' '));
    sorted(ids.map(str::to_owned).collect())
}

fn results(output: &str) -> Vec<Found> {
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
            Some(Found {
                output: text,
                ..Found::new(id, status)
            })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(output: &str) -> Vec<String> {
        listed(output).into_iter().map(|found| found.id).collect()
    }

    #[test]
    fn pytest_lists_and_results_are_read() {
        let list = "tests/test_calc.py::test_add\ntests/test_calc.py::test_sub\n\n2 tests collected in 0.01s\n";
        assert_eq!(ids(list).len(), 2);
        let run = "F.\n=================================== FAILURES ===================================\n___________________________________ test_sub ___________________________________\n\n    def test_sub():\n>       assert sub(3, 1) == 2\nE       assert 4 == 2\n\ntests/test_calc.py:6: AssertionError\n=========================== short test summary info ============================\nPASSED tests/test_calc.py::test_add\nFAILED tests/test_calc.py::test_sub - assert 4 == 2\n";
        let results = results(run);
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0],
            Found {
                output: "tests/test_calc.py::test_add".into(),
                ..Found::new("tests/test_calc.py::test_add", Status::Passed)
            }
        );
        assert_eq!(results[1].status, Status::Failed);
        assert!(results[1].output.contains("assert 4 == 2"));
    }
}
