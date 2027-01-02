//! The plugin `neruvik.debug-rust`: the program of a Cargo project under lldb-dap or gdb.
//!
//! Nothing here starts a program: the plugin answers with commands, which Neruvik runs.

use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_sdk::debuggers::setup::{
    Check, Field, FieldKind, Level, Report, Setup, SetupReply, SetupRequest, Step, Steps,
};
use neruvik_plugin_sdk::debuggers::{
    Count, Debugger, Dialect, Probe, Provider, Start, StartRequest, own_adapter,
};
use neruvik_plugin_sdk::targets::{Command, Os, Outcome};
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;
use serde_json::{Value, json};

pub const ID: &str = "neruvik.debug-rust";
/// The only debugger.
pub const DEBUGGER: &str = "native";

/// The adapters, the best one first. LLVM called it lldb-vscode before.
const ADAPTERS: [&str; 3] = ["lldb-dap", "lldb-vscode", GDB];
const GDB: &str = "gdb";
/// The first version of gdb that speaks the protocol.
const FIRST_GDB: u32 = 14;
/// This gdb starts the program before it has the breakpoints. Those before and after it need the
/// launch first.
const HASTY_GDB: u32 = 15;
/// The version of a gdb that the project names.
const OWN: &str = "own";
const BUILD: &str = "build";
/// A first build can take long, and the person can stop it.
const LONGEST_BUILD: u64 = 60 * 60 * 1000;
/// How much of the errors of a build is shown.
const MOST_ERRORS: usize = 3000;

pub struct Rust;

impl Provider for Rust {
    fn debuggers(&self, locale: &str, _: Option<Os>) -> Vec<Debugger> {
        vec![Debugger {
            id: DEBUGGER.into(),
            name: "Rust".into(),
            projects: vec!["Cargo.toml".into()],
            setup: Some(Setup {
                name: "lldb-dap / gdb".into(),
                fields: vec![Field {
                    kind: FieldKind::Adapter,
                    hint: t!("debugger.rust.setup.adapter", locale = locale).into_owned(),
                    example: "lldb-dap".into(),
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
        match adapter(request).and_then(|adapter| Ok((adapter, program(request)?))) {
            Ok((found, program)) => {
                let arguments = json!({
                    "name": "Neruvik",
                    "program": program,
                    "cwd": request.root,
                    "args": [],
                    "stopOnEntry": false,
                });
                Start::Launch {
                    adapter: found.command,
                    arguments: arguments.as_object().cloned().unwrap_or_default(),
                    dialect: found.dialect,
                }
            }
            Err(Missing::Results(probes)) => Start::Probes { probes },
            Err(Missing::Part(message)) => Start::Failed { message },
        }
    }
}

/// Why nothing can start yet.
#[derive(Debug)]
enum Missing {
    /// These have to run first.
    Results(Vec<Probe>),
    /// The message is for the person.
    Part(String),
}

/// An adapter that can start.
struct Adapter {
    command: Command,
    dialect: Dialect,
}

impl Adapter {
    fn lldb(command: Command) -> Self {
        Self {
            command,
            dialect: Dialect {
                count: Count::From,
                commands: true,
                starts_at_once: false,
            },
        }
    }

    /// `version` is absent when it does not say one.
    fn gdb(command: Command, version: Option<u32>) -> Self {
        Self {
            command,
            dialect: Dialect {
                count: Count::Passed,
                commands: true,
                starts_at_once: version == Some(HASTY_GDB),
            },
        }
    }
}

/// The adapter, or what has to come before it.
fn adapter(request: &StartRequest) -> Result<Adapter, Missing> {
    let version = |id: &str, program: &str| Probe::new(id, Command::new(program).arg("--version"));
    if let [program, args @ ..] = &request.adapter[..] {
        let command = Command::new(program).args(args);
        let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
        if !name.contains(GDB) {
            return Ok(Adapter::lldb(command));
        }
        let Some(outcome) = request.result(OWN) else {
            return Err(Missing::Results(vec![version(OWN, program)]));
        };
        return Ok(Adapter::gdb(command, outcome.output().and_then(major)));
    }
    let missing = ADAPTERS
        .iter()
        .filter(|adapter| request.result(adapter).is_none());
    let probes: Vec<Probe> = missing.map(|adapter| version(adapter, adapter)).collect();
    if !probes.is_empty() {
        return Err(Missing::Results(probes));
    }
    for adapter in ADAPTERS {
        let command = Command::new(adapter);
        match request.result(adapter) {
            Some(Outcome::Exited { stdout, .. }) if adapter == GDB => {
                let version = major(stdout);
                // One that says it in another way can still be tried.
                if version.is_none_or(|version| version >= FIRST_GDB) {
                    return Ok(Adapter::gdb(command.args(["-q", "-i", "dap"]), version));
                }
            }
            // An old one waits for messages in place of an answer.
            Some(Outcome::Exited { .. } | Outcome::TimedOut) if adapter != GDB => {
                return Ok(Adapter::lldb(command));
            }
            _ => {}
        }
    }
    let message = t!("debugger.error.no_adapter", locale = &request.locale);
    Err(Missing::Part(message.into_owned()))
}

/// What is there, or what has to run first. Cargo is not asked: a project can name one that it
/// brings itself.
fn setup(request: &SetupRequest) -> Result<SetupReply, Vec<Probe>> {
    let locale = &request.locale;
    let text = |key: &str| t!(key, locale = locale).into_owned();
    let report = |checks, steps: Option<Steps>| {
        let name = "lldb-dap / gdb";
        let missing = steps
            .as_ref()
            .map(|_| t!("debugger.setup.missing", locale = locale, name = name).into_owned());
        SetupReply::Report(Box::new(Report {
            checks,
            missing: missing.unwrap_or_default(),
            change: None,
            steps,
        }))
    };
    let (name, lost, own) = (
        text("debugger.setup.adapter"),
        text("debugger.setup.not_found"),
        text("debugger.setup.own"),
    );
    let own = own_adapter(request, &name, (&lost, &own))?;
    if let Some(own) = own {
        return Ok(report(vec![own], None));
    }
    let missing = ADAPTERS.iter().filter(|it| request.result(it).is_none());
    let probes: Vec<Probe> = missing
        .map(|it| Probe::new(*it, Command::new(*it).arg("--version")))
        .collect();
    if !probes.is_empty() {
        return Err(probes);
    }
    let lldb = ADAPTERS.iter().filter(|it| **it != GDB).find_map(|it| {
        let outcome = request.result(it)?;
        matches!(outcome, Outcome::Exited { .. } | Outcome::TimedOut).then(|| {
            // LLVM version 18.1.3
            let output = outcome.output().unwrap_or_default();
            let words = output.split_whitespace();
            let version = words.skip_while(|word| *word != "version").nth(1);
            version.map_or_else(|| (*it).to_owned(), |version| format!("{version} · {it}"))
        })
    });
    let gdb = request.result(GDB).and_then(Outcome::output);
    let (gdb, new) = gdb.map_or((None, false), |output| {
        let line = output.lines().next().unwrap_or_default();
        let version = line.split_whitespace().next_back().unwrap_or_default();
        let new = major(output).is_none_or(|version| version >= FIRST_GDB);
        (Some(version.to_owned()), new)
    });
    let works = lldb.is_some() || new;
    // One is enough, so the other is only named when it is there.
    let level = if works { Level::Right } else { Level::Wrong };
    let mut checks = Vec::new();
    if lldb.is_some() || !works {
        checks.push(Check {
            name: "lldb-dap".into(),
            note: if works {
                String::new()
            } else {
                text("debugger.rust.setup.either")
            },
            value: lldb.unwrap_or_else(|| lost.clone()),
            level,
        });
    }
    if gdb.is_some() || !works {
        let old = gdb.is_some() && !new;
        checks.push(Check {
            name: "gdb".into(),
            value: gdb.unwrap_or(lost),
            level: if old && works { Level::Limited } else { level },
            note: if old {
                text("debugger.rust.setup.old_gdb")
            } else {
                String::new()
            },
        });
    }
    let steps = (!works).then(|| Steps {
        title: t!("debugger.setup.install", locale = locale, name = "lldb-dap").into_owned(),
        about: String::new(),
        steps: vec![Step {
            text: text("debugger.setup.install_step"),
            code: match request.os {
                Some(Os::Macos) => "brew install llvm".into(),
                Some(Os::Windows) => "winget install LLVM.LLVM".into(),
                _ => "sudo apt-get install lldb\nsudo dnf install lldb".into(),
            },
            ..Step::default()
        }],
        note: String::new(),
    });
    Ok(report(checks, steps))
}

/// The version of gdb, which is at the end of the first line:
/// `GNU gdb (GDB) Fedora Linux 14.2-1.fc39`.
fn major(output: &str) -> Option<u32> {
    let version = output.lines().next()?.split_whitespace().next_back()?;
    version.split('.').next()?.parse().ok()
}

/// The program that Cargo built, or what has to come before it.
fn program(request: &StartRequest) -> Result<String, Missing> {
    let locale = &request.locale;
    let Some(outcome) = request.result(BUILD) else {
        let command = Command::new("cargo").args([
            "build",
            "--quiet",
            "--message-format=json-render-diagnostics",
        ]);
        let build = Probe {
            timeout_ms: LONGEST_BUILD,
            effect: true,
            // The programs come after all the libraries.
            tail: true,
            ..Probe::new(BUILD, command)
        };
        return Err(Missing::Results(vec![build]));
    };
    let message = match outcome {
        Outcome::Exited {
            code: Some(0),
            stdout,
            ..
        } => {
            if let Some(program) = built(stdout, &request.file) {
                return Ok(program);
            }
            t!("debugger.error.no_binary", locale = locale)
        }
        Outcome::Exited { stderr, .. } => {
            let output = errors(stderr);
            t!(
                "debugger.error.build_failed",
                locale = locale,
                output = output
            )
        }
        Outcome::NotFound => t!("debugger.error.no_cargo", locale = locale),
        Outcome::TimedOut => t!("debugger.error.build_slow", locale = locale),
        Outcome::Failed { message } => {
            t!("debugger.error.cargo", locale = locale, error = message)
        }
    };
    Err(Missing::Part(message.into_owned()))
}

/// The program whose main file is open, or else the last one of the build.
fn built(output: &str, file: &str) -> Option<String> {
    let messages = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let mut last = None;
    for message in messages.filter(|message| message["reason"] == "compiler-artifact") {
        let target = &message["target"];
        let kinds = target["kind"].as_array();
        if !kinds.is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin")) {
            continue;
        }
        let Some(program) = message["executable"].as_str() else {
            continue;
        };
        if target["src_path"] == file {
            return Some(program.into());
        }
        last = Some(program.to_owned());
    }
    last
}

/// What the compiler says from the first error on, without the warnings before it.
fn errors(output: &str) -> &str {
    let first = output
        .match_indices("error")
        .map(|(at, _)| at)
        .find(|at| *at == 0 || output[..*at].ends_with('\n'));
    let errors = output[first.unwrap_or(0)..].trim();
    &errors[..errors.floor_char_boundary(MOST_ERRORS)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_sdk::targets::ProbeResult;

    const LLDB: &str = "lldb-dap";

    fn request(results: &[(&str, Outcome)]) -> StartRequest {
        let result = |(id, outcome): &(&str, Outcome)| ProbeResult {
            id: (*id).into(),
            outcome: outcome.clone(),
        };
        StartRequest {
            debugger: DEBUGGER.into(),
            file: "/shop/src/main.rs".into(),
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

    fn ended(code: i32, stdout: &str, stderr: &str) -> Outcome {
        Outcome::Exited {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    /// The adapters that are there, without lldb-vscode.
    fn adapters(lldb: Outcome, gdb: Outcome) -> Vec<(&'static str, Outcome)> {
        vec![(LLDB, lldb), ("lldb-vscode", Outcome::NotFound), (GDB, gdb)]
    }

    fn found(request: &StartRequest) -> Adapter {
        match adapter(request) {
            Ok(adapter) => adapter,
            Err(missing) => panic!("{missing:?}"),
        }
    }

    fn message(start: Start) -> String {
        assert!(start.is_valid());
        match start {
            Start::Failed { message } => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_adapter_is_known_before_the_build() {
        let Start::Probes { probes } = Rust.start(&request(&[])) else {
            panic!("it asks first")
        };
        assert!(probes.iter().all(|probe| !probe.effect));
        let gdb = |version: &str| ended(0, &format!("GNU gdb {version}\nCopyright"), "");
        let old = adapters(Outcome::NotFound, gdb("(Debian 13.1-3) 13.1"));
        assert!(message(Rust.start(&request(&old))).contains("lldb-dap"));

        let new = adapters(Outcome::NotFound, gdb("(GDB) Fedora Linux 14.2-1.fc39"));
        let Start::Probes { probes } = Rust.start(&request(&new)) else {
            panic!("it builds")
        };
        assert!(probes[0].effect && probes[0].tail);
        let command = found(&request(&new)).command;
        assert_eq!((&*command.program, command.args.len()), (GDB, 3));
        let both = request(&adapters(ended(0, "", ""), gdb("(GDB) 15.1")));
        assert_eq!(found(&both).command.program, LLDB);
    }

    #[test]
    fn a_gdb_of_the_project_says_its_version() {
        let mut own = request(&[]);
        own.adapter = vec!["/opt/lldb-dap".into(), "-x".into()];
        assert_eq!(found(&own).dialect.count, Count::From);
        own.adapter = vec!["/opt/gdb/bin/gdb".into(), "-i".into(), "dap".into()];
        let Err(Missing::Results(probes)) = adapter(&own) else {
            panic!("it asks first")
        };
        assert_eq!(probes[0].command.program, "/opt/gdb/bin/gdb");
        for (version, at_once) in [
            ("14.2", false),
            ("15.1", true),
            ("16.2", false),
            ("?", false),
        ] {
            own.results = vec![ProbeResult {
                id: OWN.into(),
                outcome: ended(0, &format!("GNU gdb (GDB) {version}\n"), ""),
            }];
            let dialect = found(&own).dialect;
            assert_eq!(
                (dialect.count, dialect.starts_at_once),
                (Count::Passed, at_once)
            );
        }
    }

    #[test]
    fn the_open_program_of_a_build_starts() {
        let artifact = |kind: &str, source: &str, program: Value| {
            json!({"reason": "compiler-artifact", "executable": program,
                "target": {"kind": [kind], "src_path": source}})
            .to_string()
        };
        let output = [
            // The beginning of a long output is cut.
            r#"name":"cut"}"#.to_owned(),
            artifact("lib", "/shop/src/lib.rs", Value::Null),
            artifact("bin", "/shop/src/main.rs", json!("/shop/target/debug/shop")),
            artifact("bin", "/shop/src/bin/b.rs", json!("/shop/target/debug/b")),
        ]
        .join("\n");
        let mut results = adapters(ended(0, "", ""), Outcome::NotFound);
        results.push((BUILD, ended(0, &output, "")));
        let start = |file: &str| {
            let mut request = request(&results);
            request.file = file.into();
            match Rust.start(&request) {
                Start::Launch { arguments, .. } => arguments["program"].clone(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(start("/shop/src/main.rs"), "/shop/target/debug/shop");
        assert_eq!(start(""), "/shop/target/debug/b");
    }

    #[test]
    fn a_build_says_why_it_failed() {
        let after = |outcome| {
            let mut results = adapters(ended(0, "", ""), Outcome::NotFound);
            results.push((BUILD, outcome));
            message(Rust.start(&request(&results)))
        };
        let output = "warning: unused error\n\nerror[E0425]: cannot find `x`\n";
        let said = after(ended(101, "", output));
        assert!(said.ends_with(":\nerror[E0425]: cannot find `x`"), "{said}");
        let long = format!("error: {}", "ł".repeat(5000));
        assert!(after(ended(101, "", &long)).len() < 4096);
        assert!(after(ended(0, "", "")).contains("(bin)"));
        assert!(after(Outcome::NotFound).contains("cargo"));
        assert!(after(Outcome::TimedOut).contains("hour"));
    }
}
