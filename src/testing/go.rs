//! Go: `go test`.

use super::runner::{Call, Kit, Pick, Project, Reader, Spot, Whole, functions};
use super::{Found, Status, ids_of, sorted};
use serde_json::Value;
use std::path::Path;

pub(crate) struct Go;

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
        let (mut packages, names): (Vec<&str>, Vec<&str>) =
            ids_of(picks).filter_map(|id| id.split_once("::")).unzip();
        if names.is_empty() {
            return vec![Call::new("go", ["test", "-json", "./..."])];
        }
        let names = format!("^({})$", names.join("|"));
        packages.sort_unstable();
        packages.dedup();
        let args = ["test", "-json", "-run", names.as_str()];
        vec![Call::new("go", args.into_iter().chain(packages))]
    }

    fn list_reader(&self, _: &Project) -> Box<dyn Reader> {
        Whole::boxed(listed)
    }

    fn run_reader(&self, _: &Project) -> Box<dyn Reader> {
        Whole::boxed(results)
    }

    fn line(&self, _: &Project, picks: &[Pick]) -> String {
        let names: Vec<_> = ids_of(picks)
            .filter_map(|id| id.split_once("::").map(|(_, name)| name))
            .collect();
        format!("go test -run '^({})$' ./...", names.join("|"))
    }

    fn spots(&self, _: &Path, text: &str) -> Vec<Spot> {
        functions(text, |lines, index| {
            let rest = lines[index].trim_start().strip_prefix("func ")?;
            rest.starts_with("Test").then_some(rest)
        })
    }
}

fn listed(output: &str) -> Vec<Found> {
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
    sorted(ids)
}

fn results(output: &str) -> Vec<Found> {
    let mut results: Vec<Found> = Vec::new();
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
                results.push(Found::new(&id, status));
            }
            _ => {}
        }
    }
    for Found {
        id,
        status,
        output: text,
        ..
    } in &mut results
    {
        if *status == Status::Failed {
            *text = printed.remove(id.as_str()).unwrap_or_default();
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
    fn go_lists_and_json_results_are_read() {
        let list = "TestAdd\nTestSub\nok  \texample.com/calc\t0.002s\nTestOther\nok  \texample.com/other\t0.001s\n";
        assert_eq!(
            ids(list),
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
        let results = results(run);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].status, Status::Failed);
        assert!(results[0].output.contains("got 4"));
        assert_eq!(results[1].status, Status::Passed);
    }
}
