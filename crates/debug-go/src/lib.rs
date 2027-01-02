//! The plugin `neruvik.debug-go`: packages and tests of Go under Delve.
//!
//! Nothing here starts a program: the plugin answers with commands, which Neruvik runs.

use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_sdk::debuggers::setup::{
    Check, Field, FieldKind, Level, Report, Setup, SetupReply, SetupRequest, Step, Steps,
};
use neruvik_plugin_sdk::debuggers::{
    Debugger, Dialect, Hits, PORT, Provider, Start, StartRequest, own_adapter,
};
use neruvik_plugin_sdk::targets::{Command, Os, Outcome, Probe};
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;
use serde_json::json;

pub const ID: &str = "neruvik.debug-go";
/// The only debugger.
pub const DEBUGGER: &str = "delve";

/// `go install` puts programs here, which is often not in the path.
const GO_ENV: &str = "go-env";
/// More directories than anybody has in `GOPATH`.
const MOST: usize = 8;

pub struct Go;

impl Provider for Go {
    fn debuggers(&self, locale: &str, _: Option<Os>) -> Vec<Debugger> {
        vec![Debugger {
            id: DEBUGGER.into(),
            name: "Go".into(),
            files: vec!["go".into()],
            hits: vec![Hits::Exactly, Hits::Every],
            setup: Some(Setup {
                name: "Delve".into(),
                fields: vec![Field {
                    kind: FieldKind::Adapter,
                    hint: t!("debugger.go.setup.adapter", locale = locale).into_owned(),
                    example: "dlv".into(),
                }],
                targets: false,
            }),
            ..Debugger::default()
        }]
    }

    fn setup(&self, request: &SetupRequest) -> SetupReply {
        setup(request).unwrap_or_else(|probes| SetupReply::Probes { probes })
    }

    fn start(&self, request: &StartRequest) -> Start {
        if is_delve(&request.adapter) {
            return launch(request, &request.adapter);
        }
        match delve(&|probe| request.result(probe), request.os, &request.locale) {
            Ok(program) => launch(request, &[program]),
            Err(Missing::Results(probes)) => Start::Probes { probes },
            Err(Missing::Delve(message)) => Start::Failed { message },
        }
    }
}

fn version_of(id: impl Into<String>, program: &str) -> Probe {
    Probe::new(id, Command::new(program).arg("version"))
}

/// Why the program of Delve is not known.
enum Missing {
    /// These have to run first.
    Results(Vec<Probe>),
    /// It is not installed. The message is for the person.
    Delve(String),
}

/// The command of the project can be for the adapter of another language: there was only one for
/// all of them.
fn is_delve(adapter: &[String]) -> bool {
    let name = |program: &String| {
        let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
        name.contains("dlv") || name.contains("delve")
    };
    adapter.first().is_some_and(name)
}

/// The program of Delve, by the results of the probes.
fn delve<'a>(
    result: &impl Fn(&str) -> Option<&'a Outcome>,
    os: Option<Os>,
    locale: &str,
) -> Result<String, Missing> {
    let ask = |probes| Err(Missing::Results(probes));
    let works = |outcome: &Outcome| outcome.output().is_some();
    let Some(found) = result("dlv") else {
        return ask(vec![version_of("dlv", "dlv")]);
    };
    if works(found) {
        return Ok("dlv".into());
    }
    let Some(variables) = result(GO_ENV) else {
        let command = Command::new("go").args(["env", "GOBIN", "GOPATH"]);
        return ask(vec![Probe::new(GO_ENV, command)]);
    };
    let programs = installed(variables.output().unwrap_or_default(), os);
    let mut missing = Vec::new();
    for (index, program) in programs.into_iter().enumerate() {
        let id = format!("dlv-{index}");
        match result(&id) {
            None => missing.push(version_of(id, &program)),
            Some(found) if works(found) => return Ok(program),
            Some(_) => {}
        }
    }
    if missing.is_empty() {
        let message = t!("debugger.error.no_delve", locale = locale).into_owned();
        return Err(Missing::Delve(message));
    }
    ask(missing)
}

/// Where `go install` puts Delve: in `GOBIN`, or in `bin` of each directory of `GOPATH`.
fn installed(variables: &str, os: Option<Os>) -> Vec<String> {
    let (list, separator, name) = if os == Some(Os::Windows) {
        (';', '\\', "dlv.exe")
    } else {
        (':', '/', "dlv")
    };
    let mut lines = variables.lines().map(str::trim);
    let bin = lines.next().unwrap_or_default();
    let paths = lines.next().unwrap_or_default();
    let own = (!bin.is_empty()).then(|| format!("{bin}{separator}{name}"));
    let paths = paths.split(list).filter(|path| !path.is_empty());
    let paths = paths.map(|path| format!("{path}{separator}bin{separator}{name}"));
    own.into_iter().chain(paths).take(MOST).collect()
}

/// The version of Go, without the one that the project would download.
const GO: &str = "go";
/// That of the Delve that was found.
const DELVE: &str = "delve";

/// What is there, or what has to run first.
fn setup(request: &SetupRequest) -> Result<SetupReply, Vec<Probe>> {
    let locale = &request.locale;
    let text = |key: &str| t!(key, locale = locale).into_owned();
    let result = |probe: &str| request.result(probe);
    let Some(go) = result(GO) else {
        let command = Command::new("go").arg("version");
        return Err(vec![Probe::new(
            GO,
            command.variable("GOTOOLCHAIN", "local"),
        )]);
    };
    // go version go1.24.1 linux/amd64
    let word = |text: &str, index: usize| text.split_whitespace().nth(index).map(str::to_owned);
    let version = go.output().and_then(|output| word(output, 2));
    let there = version.is_some();
    let mut checks = vec![Check {
        name: "Go".into(),
        level: if there { Level::Right } else { Level::Wrong },
        value: version.map_or_else(
            || text("debugger.setup.not_found"),
            |version| version.trim_start_matches("go").to_owned(),
        ),
        note: String::new(),
    }];
    let report = |checks, missing: &str, steps| {
        let missing = (!missing.is_empty())
            .then(|| t!("debugger.setup.missing", locale = locale, name = missing).into_owned());
        SetupReply::Report(Box::new(Report {
            checks,
            missing: missing.unwrap_or_default(),
            change: None,
            steps,
        }))
    };
    if !there {
        return Ok(report(checks, "Go", None));
    }
    if is_delve(&request.adapter) {
        let (name, lost, own) = (
            text("debugger.setup.adapter"),
            text("debugger.setup.not_found"),
            text("debugger.setup.own"),
        );
        let own = own_adapter(request, &name, (&lost, &own))?;
        checks.extend(own);
        return Ok(report(checks, "", None));
    }
    match delve(&result, request.os, locale) {
        Err(Missing::Results(probes)) => Err(probes),
        Err(Missing::Delve(_)) => {
            checks.push(Check {
                name: "Delve".into(),
                value: text("debugger.setup.not_there"),
                level: Level::Wrong,
                note: text("debugger.go.setup.no_delve"),
            });
            let steps = Steps {
                title: t!("debugger.setup.install", locale = locale, name = "Delve").into_owned(),
                about: String::new(),
                steps: vec![Step {
                    text: text("debugger.setup.install_step"),
                    command: "go install github.com/go-delve/delve/cmd/dlv@latest".into(),
                    ..Step::default()
                }],
                note: String::new(),
            };
            Ok(report(checks, "Delve", Some(steps)))
        }
        Ok(program) => {
            let Some(found) = result(DELVE) else {
                return Err(vec![version_of(DELVE, &program)]);
            };
            let output = found.output().unwrap_or_default();
            let line = output
                .lines()
                .find_map(|line| line.trim().strip_prefix("Version:"));
            checks.push(Check {
                name: "Delve".into(),
                value: format!("{} · {program}", line.unwrap_or_default().trim()),
                ..Check::default()
            });
            Ok(report(checks, "", None))
        }
    }
}

/// Delve builds the package of the file by itself, or the tests in it.
fn launch(request: &StartRequest, program: &[String]) -> Start {
    let end = request.file.rfind(['/', '\\']).unwrap_or(0);
    let (separator, suffix) = if request.os == Some(Os::Windows) {
        ('\\', ".exe")
    } else {
        ('/', "")
    };
    let test = request.file.ends_with("_test.go");
    let arguments = json!({
        "request": "launch",
        "mode": if test { "test" } else { "debug" },
        "program": &request.file[..end],
        "cwd": request.root,
        // Without this the program is built in the project.
        "output": format!("{}{separator}program{suffix}", request.scratch),
        "outputMode": "remote",
        "showGlobalVariables": true,
    });
    Start::Launch {
        // It only listens on a port.
        adapter: Command::new(&program[0])
            .args(program[1..].iter().cloned())
            .args(["dap", &format!("--listen=127.0.0.1:{PORT}")]),
        arguments: arguments.as_object().cloned().unwrap_or_default(),
        dialect: Dialect::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_sdk::targets::ProbeResult;

    fn request(file: &str, results: &[(&str, Outcome)]) -> StartRequest {
        let result = |(id, outcome): &(&str, Outcome)| ProbeResult {
            id: (*id).into(),
            outcome: outcome.clone(),
        };
        StartRequest {
            debugger: DEBUGGER.into(),
            file: file.into(),
            root: "/shop".into(),
            os: Some(Os::Linux),
            listen: None,
            key: String::new(),
            scratch: "/tmp/one".into(),
            adapter: Vec::new(),
            results: results.iter().map(result).collect(),
            locale: "en".into(),
        }
    }

    fn said(stdout: &str) -> Outcome {
        Outcome::Exited {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    fn asked(start: &Start) -> Vec<&str> {
        let Start::Probes { probes } = start else {
            panic!("{start:?}")
        };
        probes.iter().map(|probe| &*probe.command.program).collect()
    }

    #[test]
    fn delve_is_found_where_go_puts_it() {
        let start = |results: &[(&str, Outcome)]| Go.start(&request("/shop/cmd/a.go", results));
        assert_eq!(asked(&start(&[])), ["dlv"]);
        let gone = ("dlv", Outcome::NotFound);
        assert_eq!(asked(&start(std::slice::from_ref(&gone))), ["go"]);
        let variables = (GO_ENV, said("\n/home/ada/go:/srv/go\n"));
        let here = ["/home/ada/go/bin/dlv", "/srv/go/bin/dlv"];
        assert_eq!(asked(&start(&[gone.clone(), variables.clone()])), here);
        let found = [
            gone.clone(),
            variables.clone(),
            ("dlv-0", Outcome::NotFound),
            ("dlv-1", said("Delve Debugger")),
        ];
        let Start::Launch {
            adapter, arguments, ..
        } = start(&found)
        else {
            panic!("it starts")
        };
        assert_eq!(adapter.program, here[1]);
        assert_eq!(arguments["program"], "/shop/cmd");
        assert_eq!(arguments["output"], "/tmp/one/program");
        assert_eq!(arguments["mode"], "debug");

        let nowhere = [
            gone.clone(),
            variables,
            ("dlv-0", Outcome::NotFound),
            ("dlv-1", Outcome::NotFound),
        ];
        let without_go = [gone, (GO_ENV, Outcome::NotFound)];
        for results in [&nowhere[..], &without_go] {
            let Start::Failed { message } = start(results) else {
                panic!("it is not installed")
            };
            assert!(message.contains("go install"), "{message}");
        }
    }

    #[test]
    fn tests_run_from_their_file() {
        let found = [("dlv", said("Delve Debugger"))];
        let start = Go.start(&request("/shop/a_test.go", &found));
        assert!(start.is_valid());
        let Start::Launch { arguments, .. } = start else {
            panic!("it starts")
        };
        assert_eq!(arguments["mode"], "test");
    }

    #[test]
    fn windows_has_other_paths() {
        let found = installed("C:\\bin\r\nC:\\go;D:\\go\r\n", Some(Os::Windows));
        let expected = [
            r"C:\bin\dlv.exe",
            r"C:\go\bin\dlv.exe",
            r"D:\go\bin\dlv.exe",
        ];
        assert_eq!(found, expected);
    }
}
