//! Scripts in `.http` files: `< {% … %}` before a request and `> {% … %}` after it, or the
//! same from a file as `< scripts/prepare.js` and `> scripts/check.js`.
//!
//! The parsing of a request's scripts is here and so is everything that runs them. The code
//! runs in `QuickJS` inside a separate process, the *worker* (see [`worker`]): it is started by
//! the first script, ended when a script runs too long, and ends by itself when idle. The
//! editor's own process never runs a line of a script.

#[cfg(feature = "http-scripts")]
mod engine;
#[cfg(feature = "http-scripts")]
mod host;
mod modules;
pub mod protocol;
#[cfg(feature = "http-scripts")]
mod worker;
#[cfg(feature = "http-scripts")]
mod xpath;

pub use protocol::{Assertion, Changes, Failure, Iteration, Level, Limits, Phase, Report, Stop};
#[cfg(feature = "http-scripts")]
pub use worker::{FLAG, main as worker_main};

use protocol::{Job, ResponseData};
use std::{collections::BTreeMap, path::Path};

/// Where the code of a script is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Between `{%` and `%}`; the code starts at this 0-based line and column of the file.
    Inline {
        code: String,
        line: usize,
        column: usize,
    },
    /// In a file, by the path written in the `.http` file.
    File(String),
}

/// One script of a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub phase: Phase,
    pub source: Source,
    /// The 0-based line of the file that starts it.
    pub line: usize,
}

/// Reads the script that starts at `lines[at]`, if one does. Returns it with the number of
/// lines it takes, or says why it cannot be read.
pub(super) fn read(
    lines: &[(usize, &str)],
    at: usize,
    phase: Phase,
) -> Option<Result<(Script, usize), String>> {
    let &(number, line) = lines.get(at)?;
    let marker = match phase {
        Phase::Pre => "<",
        Phase::Post => ">",
    };
    let rest = line.trim_start().strip_prefix(marker)?;
    if rest.starts_with(['>', '!']) {
        return None;
    }
    let rest = rest.trim_start();
    if let Some(code) = rest.strip_prefix("{%") {
        let column = line.chars().count() - code.chars().count();
        return Some(inline(lines, at, code, column, phase));
    }
    let is_script_file = !rest.is_empty()
        && !rest.contains(char::is_whitespace)
        && Path::new(rest)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("js") || e.eq_ignore_ascii_case("mjs"));
    is_script_file.then(|| {
        Ok((
            Script {
                phase,
                source: Source::File(rest.to_owned()),
                line: number,
            },
            1,
        ))
    })
}

fn inline(
    lines: &[(usize, &str)],
    at: usize,
    first: &str,
    column: usize,
    phase: Phase,
) -> Result<(Script, usize), String> {
    let number = lines[at].0;
    let mut code = String::new();
    let mut piece = first;
    let mut taken = 1;
    loop {
        if let Some(end) = piece.find("%}") {
            code.push_str(&piece[..end]);
            break;
        }
        code.push_str(piece);
        let Some(&(_, next)) = lines.get(at + taken) else {
            return Err(t!("http.script.unterminated", line = number + 1).into_owned());
        };
        code.push('\n');
        piece = next;
        taken += 1;
    }
    Ok((
        Script {
            phase,
            source: Source::Inline {
                code,
                line: number,
                column,
            },
            line: number,
        },
        taken,
    ))
}

/// What a script needs to run, apart from the values it sees.
pub struct Prepared {
    pub name: String,
    pub source: String,
    pub modules: BTreeMap<String, String>,
}

impl Script {
    /// The code of the script with the files it imports.
    ///
    /// `file` is the `.http` file the script is in, relative to the project at `root`.
    ///
    /// # Errors
    ///
    /// Fails when the script's file or one of its imports cannot be read.
    pub fn prepare(&self, root: &Path, file: &Path) -> Result<Prepared, String> {
        let file_name = slashed(file);
        let (name, source) = match &self.source {
            Source::Inline { code, line, column } => {
                // The code is padded so that its lines and columns are those of the file.
                let padded = format!("{}{}{code}", "\n".repeat(*line), " ".repeat(*column));
                (file_name, padded)
            }
            Source::File(path) => {
                let name = modules::resolve(&file_name, &format!("./{path}")).ok_or_else(|| {
                    t!("http.script.import.relative", name = path, file = file_name).into_owned()
                })?;
                let text = modules::read(root, &name).map_err(|why| {
                    t!("http.script.file.failed", path = path, why = why).into_owned()
                })?;
                (name, text)
            }
        };
        let modules = modules::collect(root, &name, &source)?;
        Ok(Prepared {
            name,
            source,
            modules,
        })
    }
}

/// `a/b.http` with `/` even where the system uses another separator.
fn slashed(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Everything about one script that ran: what it was given, so that errors can show its code,
/// and what came out.
#[derive(Clone, Debug)]
pub struct Run {
    pub phase: Phase,
    /// The file the code is in, relative to the project.
    pub name: String,
    pub source: String,
    pub modules: BTreeMap<String, String>,
    pub limits: Limits,
    pub report: Report,
}

impl Run {
    /// The line of the code the failure is at, when the failure has a position in a file this
    /// run knows.
    pub fn code_at(&self, file: &str, line: usize) -> Option<&str> {
        let text = if file == self.name {
            &self.source
        } else {
            self.modules.get(file)?
        };
        text.lines().nth(line.checked_sub(1)?)
    }
}

/// The values a script is given.
#[derive(Default)]
pub struct Input {
    pub variables: BTreeMap<String, String>,
    pub globals: BTreeMap<String, String>,
    pub environment: BTreeMap<String, String>,
    pub iteration: Option<Iteration>,
    pub response: Option<ResponseData>,
    pub limits: Limits,
    /// Whether the person trusts the project; its scripts do not run until they do.
    pub trusted: bool,
}

/// Runs `script` and returns what it did. Blocks until it is done or stopped.
pub fn run(script: &Script, root: &Path, file: &Path, input: Input) -> Run {
    if !input.trusted {
        return Run {
            phase: script.phase,
            name: slashed(file),
            source: String::new(),
            modules: BTreeMap::new(),
            limits: input.limits,
            report: Report {
                error: Some(Failure {
                    kind: "Untrusted".into(),
                    message: t!("http.script.untrusted").into_owned(),
                    ..Failure::default()
                }),
                ..Report::default()
            },
        };
    }
    let prepared = match script.prepare(root, file) {
        Ok(prepared) => prepared,
        Err(message) => {
            return Run {
                phase: script.phase,
                name: slashed(file),
                source: String::new(),
                modules: BTreeMap::new(),
                limits: input.limits,
                report: Report {
                    error: Some(Failure {
                        kind: "ImportError".into(),
                        message,
                        ..Failure::default()
                    }),
                    ..Report::default()
                },
            };
        }
    };
    let limits = input.limits;
    let job = Job {
        phase: script.phase,
        name: prepared.name.clone(),
        source: prepared.source.clone(),
        modules: prepared.modules.clone(),
        variables: input.variables,
        globals: input.globals,
        environment: input.environment,
        iteration: input.iteration,
        response: input.response,
        limits: input.limits,
    };
    let report = host::run(&job);
    Run {
        phase: script.phase,
        name: prepared.name,
        source: prepared.source,
        modules: prepared.modules,
        limits,
        report,
    }
}

#[cfg(all(test, feature = "http-scripts"))]
mod tests;

#[cfg(not(feature = "http-scripts"))]
mod host {
    use super::{Failure, Job, Report};

    pub fn run(_: &Job) -> Report {
        Report {
            error: Some(Failure {
                kind: "Unsupported".into(),
                message: t!("http.script.disabled").into_owned(),
                ..Failure::default()
            }),
            ..Report::default()
        }
    }
}

#[cfg(all(test, not(feature = "http-scripts")))]
mod disabled_tests {
    use super::*;

    #[test]
    fn disabled_scripts_fail_explicitly() {
        let script = Script {
            phase: Phase::Pre,
            source: Source::Inline {
                code: "throw 1".into(),
                line: 0,
                column: 0,
            },
            line: 0,
        };
        let input = Input {
            trusted: true,
            ..Input::default()
        };
        let outcome = run(&script, Path::new("."), Path::new("x.http"), input);
        assert_eq!(
            outcome.report.error.expect("script unavailable").kind,
            "Unsupported"
        );
    }
}
