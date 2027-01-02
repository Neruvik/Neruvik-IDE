//! Text that a `sh` in another place reads, so that values of variables are not among the
//! arguments of any program.

use crate::quote::quote;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Commands of `sh` that read lines from the standard input into `neruvik_all`, up to the one
/// that is `$neruvik_end`, and run them. A shell reads a pipe byte by byte then, so what follows is
/// left for the program.
pub const READ: &str = concat!(
    r"neruvik_n=$(printf '\n.'); neruvik_n=${neruvik_n%.}; neruvik_all=; ",
    r"while IFS= read -r neruvik_line || exit 1; ",
    r#"[ "$neruvik_line" != "$neruvik_end" ]; do "#,
    r"neruvik_all=$neruvik_all$neruvik_line$neruvik_n; done; ",
    r#"eval "$neruvik_all""#,
);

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

/// The line that ends what [`READ`] reads. No value can have it: nobody knows the run before.
#[must_use]
pub fn end(run: &str) -> String {
    format!("neruvik-end-{run}")
}

/// Commands that set the variables. Those that a shell cannot have are put before the words of
/// the program, `"$@"`, which `env` has to start.
#[must_use]
pub fn variables(variables: &BTreeMap<String, String>) -> String {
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
    text
}
