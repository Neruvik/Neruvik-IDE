//! The plugin `neruvik.debug-python`: files of Python under debugpy.
//!
//! Nothing here starts a program: the plugin answers with commands, which Neruvik runs.

use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_sdk::debuggers::setup::{
    Check, Field, FieldKind, Level, Report, Setup, SetupReply, SetupRequest, Step, Steps,
};
use neruvik_plugin_sdk::debuggers::{
    Debugger, Dialect, Exceptions, Hits, Probe, Provider, Start, StartRequest, own_adapter,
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
    fn debuggers(&self, locale: &str, _: Option<Os>) -> Vec<Debugger> {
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
            setup: Some(Setup {
                name: "debugpy".into(),
                fields: vec![Field {
                    kind: FieldKind::Adapter,
                    hint: t!("debugger.python.setup.adapter", locale = locale).into_owned(),
                    example: "python -m debugpy.adapter".into(),
                }],
                targets: false,
            }),
            ..Debugger::default()
        }]
    }

    fn setup(&self, request: &SetupRequest) -> SetupReply {
        // The interpreter of `.venv` is a program of the project.
        if !request.asked {
            return SetupReply::Report(Box::default());
        }
        setup(request).unwrap_or_else(|probes| SetupReply::Probes { probes })
    }

    fn start(&self, request: &StartRequest) -> Start {
        if let [program, args @ ..] = &request.adapter[..] {
            // The person chose the adapter, and with it the interpreter.
            return launch(request, Command::new(program).args(args), None);
        }
        let interpreters = interpreters(&request.root, request.os);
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
fn interpreters(root: &str, os: Option<Os>) -> Vec<String> {
    let windows = os == Some(Os::Windows);
    let own = |directory: &str| {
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

/// Says the version of an interpreter, and that of debugpy.
const VERSIONS: &str = "import sys
try:
    import debugpy
    found = debugpy.__version__
except ImportError:
    found = ''
print('.'.join(map(str, sys.version_info[:3])), found)";

/// What is there, or what has to run first.
fn setup(request: &SetupRequest) -> Result<SetupReply, Vec<Probe>> {
    let locale = &request.locale;
    let text = |key: &str| t!(key, locale = locale).into_owned();
    let root = request.root.as_deref().unwrap_or(".");
    let interpreters = interpreters(root, request.os);
    let mut missing: Vec<Probe> = interpreters
        .iter()
        .enumerate()
        .filter(|(index, _)| request.result(&probe(*index)).is_none())
        .map(|(index, program)| {
            Probe::new(probe(index), Command::new(program).args(["-c", VERSIONS]))
        })
        .collect();
    let texts = (text("debugger.setup.not_found"), text("debugger.setup.own"));
    let name = text("debugger.setup.adapter");
    let own = own_adapter(request, &name, (&texts.0, &texts.1)).unwrap_or_else(|probe| {
        missing.extend(probe);
        None
    });
    if !missing.is_empty() {
        return Err(missing);
    }
    let found = interpreters
        .iter()
        .enumerate()
        .filter_map(|(index, program)| {
            let output = request.result(&probe(index))?.output()?;
            let (python, debugpy) = output.trim_end_matches(['\r', '\n']).split_once(' ')?;
            Some((program, python, debugpy))
        });
    let found: Vec<_> = found.collect();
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
    let Some((program, python, _)) = found.first().copied() else {
        let check = Check {
            name: "Python".into(),
            value: texts.0,
            level: Level::Wrong,
            note: String::new(),
        };
        return Ok(report(vec![check], "Python", None));
    };
    let inside = program.strip_prefix(root).unwrap_or(program);
    let mut checks = vec![Check {
        name: "Python".into(),
        value: format!("{python} · {}", inside.trim_start_matches(['/', '\\'])),
        ..Check::default()
    }];
    if let Some(own) = own {
        checks.push(own);
        return Ok(report(checks, "", None));
    }
    let debugpy = found.iter().find(|(_, _, debugpy)| !debugpy.is_empty());
    if let Some((_, _, version)) = debugpy {
        checks.push(Check {
            name: "debugpy".into(),
            value: (*version).into(),
            ..Check::default()
        });
        return Ok(report(checks, "", None));
    }
    checks.push(Check {
        name: "debugpy".into(),
        value: text("debugger.setup.not_there"),
        level: Level::Wrong,
        note: text("debugger.python.setup.no_debugpy"),
    });
    let quote = if program.contains(' ') { "\"" } else { "" };
    // PowerShell takes a name in quotes for a text.
    let call = if quote.is_empty() || request.os != Some(Os::Windows) {
        ""
    } else {
        "& "
    };
    let steps = Steps {
        title: t!("debugger.setup.install", locale = locale, name = "debugpy").into_owned(),
        about: format!("Python {python}"),
        steps: vec![Step {
            text: text("debugger.setup.install_step"),
            command: format!("{call}{quote}{program}{quote} -m pip install debugpy"),
            ..Step::default()
        }],
        note: String::new(),
    };
    Ok(report(checks, "debugpy", Some(steps)))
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
