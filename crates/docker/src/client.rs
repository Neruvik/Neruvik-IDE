//! The command `docker`: its context, and what it says about the engine.

use neruvik_plugin_sdk::fields::{self, Field};
use neruvik_plugin_sdk::targets::{Command, FormRequest, Outcome, Probe, Target};
use rust_i18n::t;
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// The setting with the target that has the command `docker`.
pub const THROUGH: &str = "through";
/// The setting with the Docker context. Empty for the current one.
pub const CONTEXT: &str = "context";

const CONTEXTS: &str = "contexts";
const ENGINE: &str = "engine";
/// One JSON object on each line. Unlike `--format json`, every version understands it.
pub const LINES: &str = "{{json .}}";
/// How much of a message of Docker is shown.
const LONGEST: usize = 300;

/// `docker` with the chosen context.
pub fn docker(target: &Target) -> Command {
    let command = Command::new("docker");
    match target.setting(CONTEXT) {
        "" => command,
        context => command.args(["--context", context]),
    }
}

/// The words that the editor shows for [`docker`].
pub fn shown(target: &Target) -> Vec<String> {
    let command = docker(target);
    std::iter::once(command.program)
        .chain(command.args)
        .collect()
}

/// Whether a value could be read as an option. The project's file is not trusted.
pub fn is_option(value: &str) -> bool {
    value.starts_with('-')
}

/// Why a value cannot be used when it could be read as an option.
pub fn option_error(value: &str, locale: &str) -> Option<String> {
    is_option(value).then(|| t!("docker.error.option", locale = locale).into_owned())
}

/// Reads the objects of [`LINES`]. A line that was cut off or is something else is left out.
pub fn lines<T: DeserializeOwned>(output: &str) -> Vec<T> {
    let read = |line| serde_json::from_str(line).ok();
    output.lines().filter_map(read).collect()
}

/// A context as `docker context ls` lists it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Context {
    pub name: String,
    pub current: bool,
    pub docker_endpoint: String,
}

/// The probe that lists the contexts. It needs no engine.
pub fn contexts_probe() -> Probe {
    let list = ["context", "ls", "--format", LINES];
    Probe::new(CONTEXTS, Command::new("docker").args(list))
}

/// The contexts, once they are known.
pub fn contexts(target: &Target) -> Option<Vec<Context>> {
    let output = target.result(CONTEXTS)?.output()?;
    Some(lines(output))
}

/// Whether the engine is on another computer than the command `docker`, which can itself be in
/// another place than Neruvik, as far as it is known. Then no directory there can be mounted.
pub fn is_remote(target: &Target) -> bool {
    let chosen = target.setting(CONTEXT);
    contexts(target).is_some_and(|contexts| {
        contexts
            .iter()
            .find(|context| {
                if chosen.is_empty() {
                    context.current
                } else {
                    context.name == chosen
                }
            })
            .is_some_and(|context| {
                let endpoint = context.docker_endpoint.as_str();
                !endpoint.is_empty()
                    && !["unix://", "npipe://"]
                        .iter()
                        .any(|local| endpoint.starts_with(local))
            })
    })
}

/// The field for the target to run through.
pub fn through_field(locale: &str) -> Field {
    fields::target(THROUGH, t!("docker.through", locale = locale))
        .description(t!("docker.through.note", locale = locale))
        .refresh()
}

/// Whether the context has to be chosen again: it is one of the place that the target ran through
/// before.
pub fn loses_context(request: &FormRequest) -> bool {
    request.changed.as_deref() == Some(THROUGH) && !request.target.setting(CONTEXT).is_empty()
}

/// The field for the context. Adds the probe that it needs.
pub fn context_field(target: &Target, probes: &mut Vec<Probe>) -> Field {
    let locale = &target.locale;
    let mut field = fields::select(CONTEXT, t!("docker.context", locale = locale)).refresh();
    let current = (
        String::new(),
        t!("docker.context.current", locale = locale).into_owned(),
    );
    if let Some(error) = option_error(target.setting(CONTEXT), locale) {
        field = field.error(error);
    }
    if is_remote(target) {
        field = field.description(t!("docker.context.remote", locale = locale));
    }
    match (target.result(CONTEXTS), contexts(target)) {
        (None, _) => {
            probes.push(contexts_probe());
            field.options([current]).loading()
        }
        (_, Some(contexts)) => {
            let named = contexts
                .into_iter()
                .filter(|context| !context.name.is_empty())
                .map(|context| (context.name, String::new()));
            field.options(std::iter::once(current).chain(named))
        }
        (Some(outcome), None) => {
            let reason = refusal(outcome, locale).unwrap_or_default();
            field.options([current]).failed(reason)
        }
    }
}

/// The probe that asks for the version of the engine.
pub fn engine_probe(target: &Target) -> Probe {
    let version = docker(target).args(["version", "--format", LINES]);
    Probe::new(ENGINE, version)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Version {
    server: Option<Server>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[derive(Default)]
struct Server {
    version: String,
}

/// The version of the engine, or why it cannot be used. None while [`contexts_probe`] and
/// [`engine_probe`] have not run.
pub fn engine(target: &Target) -> Option<Result<String, String>> {
    let locale = &target.locale;
    let outcome = target.result(ENGINE)?;
    let listed = target.result(CONTEXTS)?;
    let chosen = target.setting(CONTEXT);
    let unknown = contexts(target)
        .is_some_and(|contexts| !contexts.iter().any(|context| context.name == chosen));
    if !chosen.is_empty() && unknown && listed.output().is_some() {
        let message = t!("docker.error.context", locale = locale, name = chosen);
        return Some(Err(message.into_owned()));
    }
    let server = outcome
        .output()
        .and_then(|text| serde_json::from_str::<Version>(text).ok())
        .and_then(|version| version.server);
    Some(match (server, refusal(outcome, locale)) {
        (Some(server), _) => Ok(server.version),
        (None, Some(reason)) => Err(reason),
        (None, None) => Err(t!("docker.error.silent", locale = locale).into_owned()),
    })
}

/// Whether the program is missing in the place of the command. Another target than this computer
/// tells it with the exit code of a shell.
fn is_missing(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::NotFound
            | Outcome::Exited {
                code: Some(127),
                ..
            }
    )
}

/// The last line that a command wrote about its failure.
pub fn reason(stderr: &str) -> String {
    let mut lines = stderr.lines().map(str::trim);
    let last = lines.rfind(|line| !line.is_empty()).unwrap_or_default();
    let text = last
        .strip_prefix("Error response from daemon: ")
        .unwrap_or(last);
    text[..text.floor_char_boundary(LONGEST)].to_owned()
}

/// Why a command that asks the engine something failed. None when it did not.
pub fn refusal(outcome: &Outcome, locale: &str) -> Option<String> {
    let text = match outcome {
        Outcome::Exited { code: Some(0), .. } => return None,
        _ if is_missing(outcome) => t!("docker.error.missing", locale = locale),
        Outcome::Failed { message } if !message.trim().is_empty() => {
            return Some(message.clone());
        }
        // Docker does not translate its messages, and has no exit code for this.
        Outcome::Exited { stderr, .. }
            if [
                "permission denied while trying to connect",
                "Access is denied",
            ]
            .iter()
            .any(|text| stderr.contains(text)) =>
        {
            t!("docker.error.denied", locale = locale)
        }
        Outcome::Exited { stderr, .. } if !reason(stderr).is_empty() => {
            t!(
                "docker.error.engine",
                locale = locale,
                reason = reason(stderr)
            )
        }
        _ => t!("docker.error.silent", locale = locale),
    };
    Some(text.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_sdk::targets::ProbeResult;
    use std::collections::BTreeMap;

    fn exited(code: i32, stdout: &str, stderr: &str) -> Outcome {
        Outcome::Exited {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    const LIST: &str = concat!(
        r#"{"Current":true,"Description":"","DockerEndpoint":"unix:///var/run/docker.sock","Error":"","Name":"default"}"#,
        "\n",
        r#"{"Current":false,"DockerEndpoint":"tcp://build:2376","Name":"build"}"#,
        "\n",
        r#"{"Current":false,"DockerEndpoint":"npipe:////./pipe/docker","Name":"desktop"}"#,
        "\n",
        r#"{"Current":false,"DockerEnd"#,
    );

    fn target(context: &str, contexts: Outcome, version: Outcome) -> Target {
        let result = |id: &str, outcome| ProbeResult {
            id: id.into(),
            outcome,
        };
        Target {
            settings: BTreeMap::from([(CONTEXT.to_owned(), context.to_owned())]),
            results: vec![result(CONTEXTS, contexts), result(ENGINE, version)],
            locale: "en".into(),
            ..Target::default()
        }
    }

    #[test]
    fn an_engine_elsewhere_is_known_by_its_endpoint() {
        for (context, remote) in [
            ("", false),
            ("build", true),
            ("desktop", false),
            ("x", false),
        ] {
            let target = target(context, exited(0, LIST, ""), Outcome::NotFound);
            assert_eq!(is_remote(&target), remote, "{context}");
        }
        let unknown = target("build", Outcome::TimedOut, Outcome::NotFound);
        assert!(!is_remote(&unknown));
    }

    #[test]
    fn the_ways_an_engine_cannot_be_used_are_told_apart() {
        let up = r#"{"Client":{"Version":"29"},"Server":{"Version":"29.1.0"}}"#;
        let down = r#"{"Client":{"Version":"29"},"Server":null}"#;
        let ask = |context: &str, version: Outcome| {
            engine(&target(context, exited(0, LIST, ""), version)).expect("both probes ran")
        };
        assert_eq!(ask("", exited(0, up, "")), Ok("29.1.0".into()));
        let socket = "permission denied while trying to connect to the docker API at unix:///x";
        let refused = "failed to connect to the docker API at unix:///x; check if the path";
        let cases = [
            (Outcome::NotFound, "docker.error.missing"),
            (
                exited(127, "", "sh: docker: not found"),
                "docker.error.missing",
            ),
            (exited(1, down, socket), "docker.error.denied"),
            (exited(0, down, ""), "docker.error.silent"),
            (Outcome::TimedOut, "docker.error.silent"),
        ];
        for (outcome, key) in cases {
            for locale in ["en", "pl"] {
                let text = refusal(&outcome, locale);
                let text =
                    text.unwrap_or_else(|| t!("docker.error.silent", locale = locale).into());
                assert_eq!(text, t!(key, locale = locale), "{outcome:?}");
            }
            assert_eq!(ask("", outcome), Err(t!(key, locale = "en").into_owned()));
        }
        let message = ask("", exited(1, down, refused)).unwrap_err();
        assert!(message.contains(refused), "{message}");
        let message = ask("gone", exited(1, "", "context not found")).unwrap_err();
        assert!(message.contains("gone"), "{message}");
    }

    #[test]
    fn a_message_of_docker_is_short_and_without_its_prefix() {
        let text = "Unable to find image\nError response from daemon: No such container: x\n\n";
        assert_eq!(reason(text), "No such container: x");
        assert!(reason(&"ż".repeat(400)).len() <= LONGEST);
        assert_eq!(reason(""), "");
    }
}
