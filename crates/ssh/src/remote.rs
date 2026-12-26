//! What the login shell on another computer gets to run a program there.
//!
//! The shell only starts `sh` with a script, so that it does not matter which one it is. The `sh`
//! stays as the parent of the program: a program that a signal ended then has an exit code like in
//! any shell, where `ssh` would end as if the connection were lost. Both have the variable that
//! marks the run.

use crate::quote::{line, quote};
use neruvik_posix_target::process;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Changes the directory, reads the variables if there is a line that ends them, and runs the
/// program. `env` starts it, so that a command of the shell with the same name is not used.
const RUN: &str = concat!(
    r#"[ -z "$1" ] || cd -- "$1" || exit 1; neruvik_end=$2; shift 2; "#,
    r#"if [ -n "$neruvik_end" ]; then "#,
    r"neruvik_n=$(printf '\n.'); neruvik_n=${neruvik_n%.}; neruvik_all=; ",
    r"while IFS= read -r neruvik_line || exit 1; ",
    r#"[ "$neruvik_line" != "$neruvik_end" ]; do "#,
    r"neruvik_all=$neruvik_all$neruvik_line$neruvik_n; done; ",
    r#"eval "$neruvik_all"; fi; env -- "$@"; exit $?"#,
);

/// Printed by [`ready`] when the host runs what it is told.
const HERE: &str = "neruvik-ready";

/// Variables that a shell keeps for itself or that change how it works. They are arguments of
/// `env` for the moment until it has started the program.
const OWN: &[&str] = &[
    "BASHOPTS",
    "BASH_VERSINFO",
    "EGID",
    "EUID",
    "GID",
    "GROUPS",
    "IFS",
    "LINENO",
    "OLDPWD",
    "OPTIND",
    "PATH",
    "PPID",
    "PWD",
    "RANDOM",
    "SECONDS",
    "SHELLOPTS",
    "SHLVL",
    "SRANDOM",
    "UID",
    "_",
];

fn is_name(name: &str) -> bool {
    !name.starts_with(|first: char| first.is_ascii_digit())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The line after the variables. No value can have it: nobody knows the run before.
fn end(run: &str) -> String {
    format!("neruvik-end-{run}")
}

/// What [`run`] reads from its standard input before the program starts. Empty without variables.
/// The values are neither in the arguments here nor in those there.
#[must_use]
pub fn input(run: &str, variables: &BTreeMap<String, String>) -> String {
    let mut text = String::new();
    for (name, value) in variables {
        let written = if is_name(name) && !OWN.contains(&name.as_str()) {
            writeln!(text, "export {name}={}", quote(value))
        } else {
            let pair = quote(&format!("{name}={value}"));
            writeln!(text, "set -- {pair} \"$@\"")
        };
        debug_assert!(written.is_ok(), "a text takes everything");
    }
    if !text.is_empty() {
        text.push_str(&end(run));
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
    let end = if variables { end(run) } else { String::new() };
    let mut words = vec!["exec", "env", &mark, "sh", "-c", RUN, "sh", directory, &end];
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
