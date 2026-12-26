//! What the login shell on another computer gets to run a program there.
//!
//! The shell only starts `sh` with a script, so that it does not matter which one it is. The `sh`
//! stays as the parent of the program: a program that a signal ended then has an exit code like in
//! any shell, where `ssh` would end as if the connection were lost. Both have the variable that
//! marks the run.

use crate::quote::{line, quote};
use neruvik_posix_target::{process, script};
use std::collections::BTreeMap;

/// Changes the directory, reads the variables if there is a line that ends them, and runs the
/// program. `env` starts it, so that a command of the shell with the same name is not used.
fn script_to_run() -> String {
    format!(
        r#"[ -z "$1" ] || cd -- "$1" || exit 1; neruvik_end=$2; shift 2; if [ -n "$neruvik_end" ]; then {}; fi; env -- "$@"; exit $?"#,
        script::READ,
    )
}

/// Printed by [`ready`] when the host runs what it is told.
const HERE: &str = "neruvik-ready";

/// What [`run`] reads from its standard input before the program starts. Empty without variables.
/// The values are neither in the arguments here nor in those there.
#[must_use]
pub fn input(run: &str, variables: &BTreeMap<String, String>) -> String {
    let mut text = script::variables(variables);
    if !text.is_empty() {
        text.push_str(&script::end(run));
        text.push('\n');
    }
    text
}

/// The text that runs a program in a directory, or in the one of the login when it is empty.
/// `variables` tells that [`input`] comes over the standard input.
#[must_use]
pub fn run(
    run: &str,
    directory: &str,
    (program, args): (&str, &[String]),
    variables: bool,
) -> String {
    let mark = process::mark(run);
    let end = if variables {
        script::end(run)
    } else {
        String::new()
    };
    let script = script_to_run();
    let mut words = vec![
        "exec", "env", &mark, "sh", "-c", &script, "sh", directory, &end,
    ];
    if program.contains('=') {
        // `env` would take it for a variable.
        words.extend(["sh", "-c", r#"exec "$0" "$@""#]);
    }
    words.push(program);
    words.extend(args.iter().map(String::as_str));
    line(words)
}

/// The text that runs a command of this plugin.
#[must_use]
pub fn own(words: &[String]) -> String {
    format!("exec {}", line(words))
}

/// The text that looks for what a run needs there, see [`process::ready`].
#[must_use]
pub fn ready(directory: &str) -> String {
    let script = format!("echo {HERE}; exec \"$@\"");
    let start = ["sh", "-c", &script, "sh"].map(str::to_owned);
    own(&[start.into(), process::ready(directory)].concat())
}

/// Whether the output of [`ready`] is from its script and not from something that the host runs
/// instead.
#[must_use]
pub fn is_here(output: &str) -> bool {
    output.lines().any(|line| line.trim_end() == HERE)
}

/// What the editor shows for [`run`]. Values of variables are left out.
#[must_use]
pub fn shown(
    directory: &str,
    program: &str,
    args: &[String],
    variables: &BTreeMap<String, String>,
) -> String {
    let mut text = String::new();
    if !directory.is_empty() {
        text = format!("cd {} && ", quote(directory));
    }
    for name in variables.keys() {
        text.push_str(name);
        text.push_str("=… ");
    }
    let words = std::iter::once(program).chain(args.iter().map(String::as_str));
    text.push_str(&line(words));
    text
}

#[cfg(test)]
mod tests;
