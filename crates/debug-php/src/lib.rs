//! The plugin `neruvik.debug-php`: files of PHP, and pages that others ask for, under Xdebug.
//!
//! Xdebug speaks a protocol of its own, so the program of the plugin is the adapter too: Neruvik
//! starts it a second time with the argument [`ADAPTER`], see [`adapter`]. The plugin itself
//! starts nothing and answers with commands.

pub mod adapter;
pub mod exchange;
mod setup;

use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_sdk::debuggers::setup::{SetupReply, SetupRequest};
use neruvik_plugin_sdk::debuggers::{
    Debugger, Dialect, Exceptions, Hits, KEY, Listens, PORT, Probe, Provider, Setting, Start,
    StartRequest,
};
use neruvik_plugin_sdk::targets::{Command, Os, Outcome};
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;
use serde_json::{Value, json};

pub const ID: &str = "neruvik.debug-php";
/// The only debugger.
pub const DEBUGGER: &str = "xdebug";
/// The argument that makes the program of the plugin the adapter.
pub const ADAPTER: &str = "adapter";
/// The argument that makes it the process that has the port, see [`exchange`].
pub const EXCHANGE: &str = "exchange";

/// Says the version of Xdebug, also after warnings that PHP prints first.
const ASK: &str = "echo 'xdebug=', phpversion('xdebug');";
/// The first probe is for PHP as it is, and the second one loads Xdebug.
const PROBES: [&str; 2] = ["php", "php-with-xdebug"];

pub struct Php;

impl Provider for Php {
    fn debuggers(&self, locale: &str, _: Option<Os>) -> Vec<Debugger> {
        vec![Debugger {
            id: DEBUGGER.into(),
            name: "PHP".into(),
            files: vec!["php".into()],
            hits: vec![Hits::Exactly, Hits::Every],
            exceptions: Some(Exceptions {
                example: r"App\CartError".into(),
                errors: t!("debugger.php.errors", locale = locale).into_owned(),
            }),
            variable: "$total".into(),
            evaluate: t!("debugger.php.evaluate", locale = locale).into_owned(),
            listens: Some(listens(locale)),
            setup: Some(setup::page(locale)),
            ..Debugger::default()
        }]
    }

    fn setup(&self, request: &SetupRequest) -> SetupReply {
        setup::setup(request)
    }

    fn start(&self, request: &StartRequest) -> Start {
        if let Some(port) = request.listen {
            return launch(
                json!({"request": "attach", "port": port, "key": request.key,
                "cwd": request.root}),
            );
        }
        let outcomes = PROBES.map(|probe| request.result(probe));
        let [Some(plain), Some(loaded)] = outcomes else {
            let probes = PROBES.into_iter().zip([&[][..], &adapter::LOAD]);
            let ask = |args: &[&str]| {
                let command = Command::new("php")
                    .args(args.iter().copied())
                    .args(["-r", ASK]);
                command.variable("XDEBUG_MODE", "off")
            };
            let probes = probes.map(|(id, args)| Probe::new(id, ask(args)));
            return Start::Probes {
                probes: probes.collect(),
            };
        };
        let locale = &request.locale;
        for (outcome, load) in [(plain, false), (loaded, true)] {
            let message = match outcome {
                Outcome::Exited { stdout, .. } => {
                    let version = stdout
                        .rsplit_once("xdebug=")
                        .map_or("", |(_, it)| it.trim());
                    let major = version.split('.').next().unwrap_or_default();
                    match major.parse::<u32>() {
                        Ok(3..) => {
                            return launch(json!({"request": "launch", "program": request.file,
                                "cwd": request.root, "loadXdebug": load}));
                        }
                        Ok(_) => {
                            t!(
                                "debugger.error.old_xdebug",
                                locale = locale,
                                version = version
                            )
                        }
                        Err(_) => continue,
                    }
                }
                Outcome::NotFound => t!("debugger.error.no_php", locale = locale),
                Outcome::TimedOut => t!("debugger.error.php_silent", locale = locale),
                Outcome::Failed { message } => {
                    t!("debugger.error.php", locale = locale, error = message)
                }
            };
            return Start::Failed {
                message: message.into_owned(),
            };
        }
        Start::Failed {
            message: t!("debugger.error.no_xdebug", locale = locale).into_owned(),
        }
    }
}

/// What the panel shows while it waits for programs, and what `php.ini` needs.
fn listens(locale: &str) -> Listens {
    let settings = [
        ("xdebug.mode", "debug"),
        ("xdebug.start_with_request", "trigger"),
        ("xdebug.client_host", "127.0.0.1"),
        ("xdebug.client_port", PORT),
    ];
    let setting = |(name, value): (&str, &str)| Setting {
        name: name.into(),
        value: value.into(),
    };
    Listens {
        projects: vec!["composer.json".into()],
        port: adapter::PORT,
        waiting: t!("debugger.php.waiting", locale = locale, port = PORT).into_owned(),
        about: t!("debugger.php.waiting.about", locale = locale, key = KEY).into_owned(),
        settings: settings.map(setting).into(),
        note: t!("debugger.php.waiting.where", locale = locale).into_owned(),
    }
}

fn launch(arguments: Value) -> Start {
    let program = match std::env::current_exe() {
        Ok(program) => program.to_string_lossy().into_owned(),
        Err(error) => {
            return Start::Failed {
                message: error.to_string(),
            };
        }
    };
    let Value::Object(arguments) = arguments else {
        unreachable!("the arguments are an object")
    };
    Start::Launch {
        adapter: Command::new(program).arg(ADAPTER),
        arguments,
        dialect: Dialect::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_sdk::targets::ProbeResult;

    fn request(outcomes: &[Outcome]) -> StartRequest {
        let outcomes = PROBES.into_iter().zip(outcomes.iter().cloned());
        StartRequest {
            debugger: DEBUGGER.into(),
            file: "/shop/index.php".into(),
            root: "/shop".into(),
            os: Some(Os::Linux),
            listen: None,
            key: String::new(),
            scratch: "/tmp/one".into(),
            adapter: Vec::new(),
            results: outcomes
                .map(|(id, outcome)| ProbeResult {
                    id: id.into(),
                    outcome,
                })
                .collect(),
            locale: "en".into(),
        }
    }

    fn said(version: &str) -> Outcome {
        Outcome::Exited {
            code: Some(0),
            stdout: format!("Warning: something\nxdebug={version}"),
            stderr: String::new(),
        }
    }

    #[test]
    fn xdebug_is_loaded_when_it_is_only_installed() {
        let start = |outcomes: &[Outcome]| {
            let start = Php.start(&request(outcomes));
            assert!(start.is_valid());
            start
        };
        assert!(matches!(start(&[]), Start::Probes { probes } if probes.len() == 2));
        for (plain, loaded, load) in [("3.4.1", "", false), ("", "3.2.0", true)] {
            let Start::Launch {
                adapter, arguments, ..
            } = start(&[said(plain), said(loaded)])
            else {
                panic!("it starts")
            };
            assert_eq!(adapter.args, [ADAPTER]);
            assert_eq!(arguments["loadXdebug"], load);
        }
        let message = |outcomes: &[Outcome]| match start(outcomes) {
            Start::Failed { message } => message,
            other => panic!("{other:?}"),
        };
        assert!(message(&[said(""), said("")]).contains("no Xdebug"));
        assert!(message(&[said("2.9.8"), said("")]).contains("2.9.8"));
        assert!(message(&[Outcome::NotFound, Outcome::NotFound]).contains("not installed"));
    }

    #[test]
    fn it_waits_without_a_php_on_this_computer() {
        let mut request = request(&[]);
        request.listen = Some(9010);
        let Start::Launch { arguments, .. } = Php.start(&request) else {
            panic!("it starts")
        };
        assert_eq!(arguments["request"], "attach");
        assert_eq!(arguments["port"], 9010);
        let debuggers = Php.debuggers("en", None);
        let listens = debuggers[0].listens.as_ref().expect("it waits");
        assert!(listens.waiting.contains(PORT), "{}", listens.waiting);
    }
}
