//! The plugin `neruvik.debug-python`: files of Python under debugpy.
//!
//! Nothing here starts a program: the plugin answers with commands, which Neruvik runs.

use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_sdk::debuggers::{
    Debugger, Dialect, Exceptions, Hits, Probe, Provider, Start, StartRequest,
};
use neruvik_plugin_sdk::targets::{Command, Os};
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;
use serde_json::json;

pub const ID: &str = "neruvik.debug-python";
/// The only debugger.
pub const DEBUGGER: &str = "debugpy";

/// debugpy stops when the condition is true, and also when the number of hits is right. This is
/// one condition for both. The program keeps the count, in a module that is always there.
const COUNTED: &str = "(${condition}) and \
    (lambda hits: hits.append(0) or len(hits) ${test})\
    (__import__('sys').__dict__.setdefault('_neruvik_hits', {}).setdefault(${place}, []))";

/// Says whether an interpreter has debugpy. Python 2 fails.
const ASK: &str = "import importlib.util as u; print(u.find_spec('debugpy') is not None)";

pub struct Python;

impl Provider for Python {
    fn debuggers(&self, _: &str, _: Option<Os>) -> Vec<Debugger> {
        vec![Debugger {
            id: DEBUGGER.into(),
            name: "Python".into(),
            files: vec!["py".into()],
            hits: vec![Hits::Exactly, Hits::Every],
            counted: Some(COUNTED.into()),
            exceptions: Some(Exceptions {
                example: "ValueError".into(),
                ..Exceptions::default()
            }),
            ..Debugger::default()
        }]
    }

    fn start(&self, request: &StartRequest) -> Start {
        if let [program, args @ ..] = &request.adapter[..] {
            // The person chose the adapter, and with it the interpreter.
            return launch(request, Command::new(program).args(args), None);
        }
        let interpreters = interpreters(request);
        let asked = interpreters.iter().enumerate();
        let missing: Vec<Probe> = asked
            .filter(|(index, _)| request.result(&probe(*index)).is_none())
            .map(|(index, program)| {
                Probe::new(probe(index), Command::new(program).args(["-c", ASK]))
            })
            .collect();
        if !missing.is_empty() {
            return Start::Probes { probes: missing };
        }
        let answer = |index: usize| request.result(&probe(index))?.output().map(str::trim);
        let works = |index: &usize| answer(*index).is_some();
        let Some(chosen) = (0..interpreters.len()).find(works) else {
            let message = t!("debugger.error.no_python", locale = &request.locale);
            return Start::Failed {
                message: message.into_owned(),
            };
        };
        // debugpy can be in another interpreter than the one of the project.
        let has_debugpy = |index: &usize| answer(*index) == Some("True");
        let Some(adapter) = (0..interpreters.len()).find(has_debugpy) else {
            let message = t!(
                "debugger.error.no_debugpy",
                locale = &request.locale,
                python = interpreters[chosen]
            );
            return Start::Failed {
                message: message.into_owned(),
            };
        };
        let adapter = Command::new(&interpreters[adapter]).args(["-m", "debugpy.adapter"]);
        launch(request, adapter, Some(&interpreters[chosen]))
    }
}

fn probe(index: usize) -> String {
    format!("python-{index}")
}

/// The interpreters to try, the one of the project first.
fn interpreters(request: &StartRequest) -> Vec<String> {
    let windows = request.os == Some(Os::Windows);
    let own = |directory: &str| {
        let root = &request.root;
        if windows {
            format!(r"{root}\{directory}\Scripts\python.exe")
        } else {
            format!("{root}/{directory}/bin/python")
        }
    };
    // On Windows python3 is often only a link to the store.
    let names = if windows {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    };
    let own = [".venv", "venv"].map(own);
    own.into_iter().chain(names.map(Into::into)).collect()
}

fn launch(request: &StartRequest, adapter: Command, interpreter: Option<&str>) -> Start {
    let mut arguments = json!({
        "type": "python",
        "request": "launch",
        "name": "Neruvik",
        "program": request.file,
        "cwd": request.root,
        "console": "internalConsole",
        "justMyCode": true,
        "stopOnEntry": false,
    });
    if let Some(interpreter) = interpreter {
        arguments["python"] = json!([interpreter]);
    }
    Start::Launch {
        adapter,
        arguments: arguments.as_object().cloned().unwrap_or_default(),
        dialect: Dialect::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_sdk::targets::{Outcome, ProbeResult};

    fn request(os: Os, results: &[Outcome]) -> StartRequest {
        let results = results.iter().enumerate();
        StartRequest {
            debugger: DEBUGGER.into(),
            file: "/shop/app.py".into(),
            root: "/shop".into(),
            os: Some(os),
            listen: None,
            key: String::new(),
            scratch: "/tmp/one".into(),
            adapter: Vec::new(),
            results: results
                .map(|(index, outcome)| ProbeResult {
                    id: probe(index),
                    outcome: outcome.clone(),
                })
                .collect(),
            locale: "en".into(),
        }
    }

    fn said(text: &str) -> Outcome {
        Outcome::Exited {
            code: Some(0),
            stdout: format!("{text}\n"),
            stderr: String::new(),
        }
    }

    #[test]
    fn the_environment_of_the_project_comes_first() {
        let programs = |os| {
            let Start::Probes { probes } = Python.start(&request(os, &[])) else {
                panic!("it asks first")
            };
            let programs = probes.into_iter().map(|probe| probe.command.program);
            programs.collect::<Vec<_>>()
        };
        let names = [
            "/shop/.venv/bin/python",
            "/shop/venv/bin/python",
            "python3",
            "python",
        ];
        assert_eq!(programs(Os::Linux), names);
        assert_eq!(programs(Os::Windows)[0], r"/shop\.venv\Scripts\python.exe");
    }

    #[test]
    fn debugpy_can_be_in_another_interpreter() {
        let (gone, no, yes) = (Outcome::NotFound, said("False"), said("True"));
        let start = |results: [&Outcome; 4]| {
            let start = Python.start(&request(Os::Linux, &results.map(Clone::clone)));
            assert!(start.is_valid());
            start
        };
        let Start::Launch {
            adapter, arguments, ..
        } = start([&no, &gone, &yes, &yes])
        else {
            panic!("it starts")
        };
        assert_eq!(adapter.program, "python3");
        assert_eq!(arguments["python"], json!(["/shop/.venv/bin/python"]));
        let message = |results| match start(results) {
            Start::Failed { message } => message,
            other => panic!("{other:?}"),
        };
        let install = "/shop/.venv/bin/python -m pip install debugpy";
        assert!(message([&no, &gone, &no, &gone]).contains(install));
        assert!(message([&gone; 4]).contains("Python 3"));
    }

    #[test]
    fn a_chosen_adapter_is_taken_as_it_is() {
        let mut request = request(Os::Linux, &[]);
        request.adapter = vec!["/opt/python".into(), "-m".into(), "debugpy.adapter".into()];
        let Start::Launch {
            adapter, arguments, ..
        } = Python.start(&request)
        else {
            panic!("it starts")
        };
        assert_eq!(adapter.program, "/opt/python");
        assert_eq!(adapter.args, ["-m", "debugpy.adapter"]);
        assert!(!arguments.contains_key("python"));
    }
}
