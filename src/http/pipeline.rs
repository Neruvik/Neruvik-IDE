//! What happens to a request in the thread that sends it: the scripts above it, the
//! building of the request from what they set, and the scripts below it once the response
//! is in. The interface's thread never waits for a script, for the worker or for a token.
//!
//! Nothing here touches the editor, so the module can move into a plugin.

use super::{
    Captured, Environment, Request, Scope, Source, Value, oauth, request_at,
    script::{self, Changes, Input, Iteration, Limits, Script},
    syntax::Origin,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The scripts of a request, and the pass of `# @foreach` it is in.
#[derive(Default)]
pub(super) struct Scripts {
    pub pre: Vec<Script>,
    pub post: Vec<Script>,
    pub iteration: Option<Iteration>,
    /// The tokens the request asks for.
    pub tokens: Vec<String>,
}

impl Scripts {
    /// Whether anything has to happen before the request can be built.
    pub fn first(&self) -> bool {
        !self.pre.is_empty() || !self.tokens.is_empty()
    }
}

/// A request that is built in the sending thread, because something has to run first.
pub(super) struct Deferred {
    pub text: String,
    pub line: usize,
    pub overrides: BTreeMap<String, String>,
    pub selected: Option<String>,
    pub environment: Environment,
    pub captured: Captured,
}

/// What the scripts and the tokens did around one request.
#[derive(Default)]
pub struct Effects {
    pub runs: Vec<script::Run>,
    /// The tokens the request used.
    pub auth: Vec<oauth::Used>,
    /// What the scripts did to `client.global`, in the end.
    pub globals: Changes,
}

/// The values the scripts see, kept up to date as they change.
pub(super) struct Session {
    pub variables: BTreeMap<String, String>,
    pub globals: BTreeMap<String, String>,
    pub environment: BTreeMap<String, String>,
    pub iteration: Option<Iteration>,
    pub limits: Limits,
}

impl Session {
    pub(super) fn input(&self) -> Input {
        Input {
            variables: self.variables.clone(),
            globals: self.globals.clone(),
            environment: self.environment.clone(),
            iteration: self.iteration.clone(),
            response: None,
            limits: self.limits,
        }
    }
}

/// The text of each value, for a script.
fn texts(values: &BTreeMap<String, Value>) -> BTreeMap<String, String> {
    values
        .iter()
        .map(|(name, value)| (name.clone(), value.text.clone()))
        .collect()
}

/// Runs `script` with what `session` holds, and takes in what it changed. Returns the run.
pub(super) fn run_script(
    script: &Script,
    root: &Path,
    file: &Path,
    session: &mut Session,
    effects: &mut Effects,
    input: Input,
) -> script::Run {
    let ran = script::run(script, root, file, input);
    for (name, text) in &ran.report.variables.set {
        session.variables.insert(name.clone(), text.clone());
    }
    for name in &ran.report.variables.cleared {
        session.variables.remove(name);
    }
    ran.report.globals.apply(&mut session.globals);
    effects.globals.merge(&ran.report.globals);
    ran
}

/// A request that could not be built because a script failed or the variables are missing.
pub(super) struct Refused {
    pub error: String,
}

/// The request, built, with what the scripts above it did.
pub(super) struct Built {
    pub name: String,
    pub request: Request,
    pub session: Session,
}

/// Runs the scripts above a request and builds it. `request` is the request when it was built
/// already, which is only possible when no script comes first.
///
/// # Errors
///
/// Fails when a script fails, or when the request cannot be built.
pub(super) fn build(
    name: String,
    request: Option<Request>,
    deferred: Deferred,
    scripts: &Scripts,
    paths: (&Path, &Path, &Path),
    (limits, kit): (Limits, &oauth::Kit),
    effects: &mut Effects,
) -> Result<Built, Refused> {
    let (file, root, directory) = paths;
    let Deferred {
        text,
        line,
        mut overrides,
        selected,
        environment,
        mut captured,
    } = deferred;
    let scope = Scope::new(&text, &captured, &environment).with_overrides(overrides.clone());
    let mut session = Session {
        variables: texts(&scope.all()),
        globals: texts(&captured),
        environment: BTreeMap::new(),
        iteration: scripts.iteration.clone(),
        limits,
    };
    session.environment.clone_from(&session.variables);
    if let Some(request) = request {
        return Ok(Built {
            name,
            request,
            session,
        });
    }
    for script in &scripts.pre {
        let input = session.input();
        let ran = run_script(script, root, file, &mut session, effects, input);
        let failure = ran.report.error.clone();
        effects.runs.push(ran);
        if let Some(failure) = failure {
            return Err(Refused {
                error: t!("http.script.pre_failed", error = describe(&failure, file)).into_owned(),
            });
        }
    }
    // What the scripts set wins over everything else, as a `run` line's variables do.
    overrides.extend(
        session
            .variables
            .iter()
            .map(|(name, text)| (name.clone(), text.clone())),
    );
    captured.retain(|name, _| session.globals.contains_key(name));
    for (name, text) in &session.globals {
        if captured.get(name).is_none_or(|value| &value.text != text) {
            let value = Value {
                text: text.clone(),
                source: Source::Captured(name.clone()),
            };
            captured.insert(name.clone(), value);
        }
    }
    let tokens = acquire_tokens(&scripts.tokens, kit, &text, &captured, &environment, &overrides, effects)?;
    let scope = Scope::new(&text, &captured, &environment)
        .with_overrides(overrides)
        .with_tokens(tokens);
    let (built, mut request) =
        request_at(&text, line, &scope, directory).map_err(|error| Refused { error })?;
    request.origin = Origin {
        file: file.display().to_string(),
        line,
        name: built.clone(),
        environment: selected,
    };
    Ok(Built {
        name: built,
        request,
        session,
    })
}

/// Gets the tokens a request asks for, blocking while a person signs in when that is needed.
fn acquire_tokens(
    names: &[String],
    kit: &oauth::Kit,
    text: &str,
    captured: &Captured,
    environment: &Environment,
    overrides: &BTreeMap<String, String>,
    effects: &mut Effects,
) -> Result<BTreeMap<String, String>, Refused> {
    let mut tokens = BTreeMap::new();
    if names.is_empty() {
        return Ok(tokens);
    }
    let scope = Scope::new(text, captured, environment).with_overrides(overrides.clone());
    let values = texts(&scope.all());
    let fill = |value: &str| super::vars::substitute(value, &scope, &mut Vec::new());
    for name in names {
        let config = oauth::config::read(name, &values, &fill).map_err(|error| Refused { error })?;
        let (result, used) = kit.token(&config, oauth::Force::No);
        effects.auth.push(used);
        match result {
            Ok(token) => {
                tokens.insert(name.clone(), token.access_token);
            }
            Err(error) => {
                return Err(Refused {
                    error: t!("http.auth.error.token", name = name, error = error).into_owned(),
                });
            }
        }
    }
    Ok(tokens)
}

/// `ReferenceError: x is not defined (requests.http:9:30)`.
pub fn describe(failure: &script::Failure, file: &Path) -> String {
    let place = match (&failure.file, failure.line, failure.column) {
        (Some(name), Some(line), Some(column)) => format!(" ({name}:{line}:{column})"),
        (Some(name), Some(line), None) => format!(" ({name}:{line})"),
        _ if failure.line.is_some() => {
            format!(" ({}:{})", file.display(), failure.line.unwrap_or_default())
        }
        _ => String::new(),
    };
    match failure.stop {
        Some(script::Stop::Time) => format!("{}{place}", t!("http.script.stopped.time")),
        Some(script::Stop::Memory) => format!("{}{place}", t!("http.script.stopped.memory")),
        Some(script::Stop::Delay) => format!("{}{place}", t!("http.script.stopped.delay")),
        Some(script::Stop::Killed) => t!("http.script.stopped.killed").into_owned(),
        None if failure.message.is_empty() => format!("{}{place}", failure.kind),
        None => format!("{}: {}{place}", failure.kind, failure.message),
    }
}

/// The path of `file` for the dock: the same text the engine puts in error positions.
pub fn name_of(path: &PathBuf) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
