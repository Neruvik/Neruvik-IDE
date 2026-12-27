//! Rust: `cargo test`.

use super::runner::{Call, Kit, Pick, Project, Reader, Spot, Whole, functions};
use super::{Found, Status, ids_of, sorted};
use std::path::Path;

pub(crate) struct Cargo;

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
        let args = ["test", "--quiet", "--", "--list", "--format", "terse"];
        Call::new("cargo", args)
    }

    fn run(&self, _: &Project, picks: &[Pick]) -> Vec<Call> {
        let mut args = vec!["test", "--"];
        if !picks.is_empty() {
            args.push("--exact");
            args.extend(ids_of(picks));
        }
        vec![Call::new("cargo", args)]
    }

    fn list_reader(&self, _: &Project) -> Box<dyn Reader> {
        Whole::boxed(listed)
    }

    fn run_reader(&self, _: &Project) -> Box<dyn Reader> {
        Whole::boxed(results)
    }

    fn line(&self, _: &Project, picks: &[Pick]) -> String {
        if picks.is_empty() {
            return "cargo test".into();
        }
        let ids: Vec<_> = ids_of(picks).collect();
        format!("cargo test -- --exact {}", ids.join(" "))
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
}

fn listed(output: &str) -> Vec<Found> {
    let ids = output
        .lines()
        .filter_map(|line| line.strip_suffix(": test"));
    sorted(ids.map(str::to_owned).collect())
}

fn results(output: &str) -> Vec<Found> {
    let mut results: Vec<Found> = output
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
            Some(Found::new(id.trim(), status))
        })
        .collect();
    // ---- module::name stdout ---- … up to the next section.
    for Found {
        id,
        status,
        output: text,
        ..
    } in &mut results
    {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(output: &str) -> Vec<String> {
        listed(output).into_iter().map(|found| found.id).collect()
    }

    #[test]
    fn cargo_lists_and_results_are_read() {
        let list = "calc::tests::adds: test\ncalc::tests::subtracts: test\nbench_x: benchmark\n";
        assert_eq!(ids(list), ["calc::tests::adds", "calc::tests::subtracts"]);
        let run = "running 3 tests\ntest calc::tests::adds ... ok\ntest calc::tests::subtracts ... FAILED\ntest slow ... ignored, takes long\n\nfailures:\n\n---- calc::tests::subtracts stdout ----\nassertion `left == right` failed\n  left: 1\n right: 2\n\nfailures:\n    calc::tests::subtracts\n";
        let results = results(run);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].status, Status::Passed);
        assert_eq!(results[1].status, Status::Failed);
        assert!(
            results[1].output.contains("left: 1"),
            "{}",
            results[1].output
        );
        assert_eq!(results[2].status, Status::Skipped);
    }
}
