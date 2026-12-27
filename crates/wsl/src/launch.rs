//! What runs in a distribution.
//!
//! `wsl.exe --exec` starts one `sh` with a script that is the same every time. All that comes from
//! the person or the project, the directory, the variables, the program and its arguments, reaches
//! it over its standard input: the command line of Windows and how `wsl.exe` reads it do not
//! matter then, and nothing of it is in a list of processes of Windows. The `sh` stays as the
//! parent of the program, so that a signal gives the usual exit code, and both have the variable
//! that marks the run.

use crate::distributions;
use crate::paths::There;
use neruvik_plugin_sdk::targets::Command;
use neruvik_posix_target::quote::{line, quote};
use neruvik_posix_target::{process, script};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Where programs run.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Session {
    pub distribution: String,
    /// Empty for the default one of the distribution.
    pub user: String,
    /// With the environment of the login shell of the user.
    pub login: bool,
}

/// The exit code of [`ready`] without `/proc`, and without the directory.
pub use neruvik_posix_target::process::{NO_DIRECTORY, NO_PROC};
/// What starts the line of [`ready`] that says that all is there.
const HERE: &str = "neruvik-ready ";

/// Takes the environment of the login shell of the user, and then does what [`script::READ`]
/// does. The shell reads its profile files, as an interactive one too, because tools such as nvm
/// add themselves where only interactive shells look. Whatever those files write goes nowhere
/// and they read nothing. The environment goes through a file of the user's own, because an
/// interactive shell closes the other ways. The arguments are the command for the shell, without
/// the name of the file, what to say when no shell runs it, as when a profile starts another
/// shell instead, and the line that ends the script.
const LOGIN: &str = concat!(
    r#"neruvik_s=$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f7); "#,
    r#"[ -n "$neruvik_s" ] || neruvik_s=$SHELL; "#,
    "case $neruvik_s in ''|*/csh|*/tcsh|*/nologin|*/false) neruvik_s=/bin/sh;; esac; ",
    r#"[ -x "$neruvik_s" ] || neruvik_s=/bin/sh; "#,
    "neruvik_f=$(mktemp /tmp/neruvik-XXXXXX) || exit 1; ",
    r#"trap 'rm -f "$neruvik_f"' EXIT; trap 'exit 143' HUP INT TERM; "#,
    "for neruvik_i in -i ''; do ",
    r#""$neruvik_s" -l $neruvik_i -c "$1 $neruvik_f" </dev/null >/dev/null 2>&1; "#,
    r#"[ -s "$neruvik_f" ] && break; done; "#,
    r#"[ -s "$neruvik_f" ] || { printf '%s %s\n' "$2" "$neruvik_s" >&2; exit 1; }; "#,
    r#". "$neruvik_f"; rm -f "$neruvik_f"; trap - EXIT HUP INT TERM; neruvik_end=$3; "#,
);

/// What the login shell starts: the environment as `sh` reads it.
const ENVIRONMENT: &str = r#"umask 077; export -p > "$1""#;

impl Session {
    /// `wsl.exe` up to the program that it runs in the distribution.
    fn exec(&self) -> Vec<String> {
        let mut args = vec!["--distribution".to_owned(), self.distribution.clone()];
        if !self.user.is_empty() {
            args.extend(["--user".into(), self.user.clone()]);
        }
        args.push("--exec".into());
        args
    }

    /// Runs the script of `body` in the distribution. `end` is a line that `body` does not have,
    /// and `silent` what to say when the login shell does not run it.
    fn run(&self, mark: Option<&str>, end: &str, mut body: String, silent: &str) -> Command {
        let mut args = self.exec();
        if let Some(run) = mark {
            args.extend(["env".into(), process::mark(run)]);
        }
        args.extend(["sh".into(), "-c".into()]);
        if self.login {
            let shell = line(["exec", "sh", "-c", ENVIRONMENT, "sh"]);
            args.push(format!("{LOGIN}{}", script::READ));
            args.extend(["sh".into(), shell, silent.to_owned(), end.to_owned()]);
        } else {
            args.push(format!("neruvik_end=$1; {}", script::READ));
            args.extend(["sh".into(), end.to_owned()]);
        }
        body.push_str(end);
        body.push('\n');
        distributions::client(args).input(body)
    }

    /// Runs a program. The process has the mark of `run`.
    #[must_use]
    pub fn program(
        &self,
        run: &str,
        directory: Option<&There>,
        (program, args): (&str, &[String]),
        variables: &BTreeMap<String, String>,
        silent: &str,
    ) -> Command {
        let mut body = String::new();
        if let Some(directory) = directory {
            change(&mut body, directory, 1);
        }
        let mut words = Vec::new();
        if program.contains('=') {
            // `env` would take it for a variable.
            words.extend(["sh", "-c", r#"exec "$0" "$@""#]);
        }
        words.push(program);
        words.extend(args.iter().map(String::as_str));
        let _ = writeln!(body, "set -- {}", line(words));
        body.push_str(&script::variables(variables));
        // `env` starts it, so that a command of the shell with the same name is not used.
        body.push_str("env -- \"$@\"; exit $?\n");
        self.run(Some(run), &script::end(run), body, silent)
    }

    /// Looks for what a run needs there: the user, `/proc` and the directory. It starts the
    /// distribution when it is stopped.
    #[must_use]
    pub fn ready(&self, directory: Option<&There>, silent: &str) -> Command {
        let mut body = format!("[ -r /proc/uptime ] && [ -r /proc/self/stat ] || exit {NO_PROC}\n");
        if let Some(directory) = directory {
            change(&mut body, directory, NO_DIRECTORY);
        }
        let _ = writeln!(body, "printf '{HERE}%s\\n' \"$(id -un)\"");
        self.run(None, "neruvik-end-ready", body, silent)
    }

    /// Ends the processes of a run, as its user.
    #[must_use]
    pub fn end(&self, words: Vec<String>) -> Command {
        distributions::client(self.exec().into_iter().chain(words))
    }

    /// The program and arguments that the editor shows. Values of variables are left out.
    #[must_use]
    pub fn shown(
        &self,
        directory: Option<&str>,
        (program, args): (&str, &[String]),
        variables: &BTreeMap<String, String>,
    ) -> Vec<String> {
        let mut text = String::new();
        if let Some(directory) = directory {
            text = format!("cd {} && ", quote(directory));
        }
        for name in variables.keys() {
            text.push_str(name);
            text.push_str("=… ");
        }
        let words = std::iter::once(program).chain(args.iter().map(String::as_str));
        text.push_str(&line(words));
        let shell = if self.login { "-lc" } else { "-c" };
        let mut shown = vec![distributions::PROGRAM.to_owned()];
        shown.extend(self.exec());
        shown.extend(["sh".into(), shell.into(), text]);
        shown
    }
}

fn change(body: &mut String, directory: &There, code: i32) {
    let _ = match directory {
        There::Linux(path) => writeln!(body, "cd -- {} || exit {code}", quote(path)),
        There::Windows(path) => writeln!(
            body,
            "neruvik_d=$(wslpath -u {}) && cd -- \"$neruvik_d\" || exit {code}",
            quote(path)
        ),
    };
}

/// The user that [`Session::ready`] ran as, when its script ran to the end.
#[must_use]
pub fn ready_user(output: &str) -> Option<&str> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(HERE))
        .map(str::trim_end)
}

#[cfg(test)]
mod tests;
