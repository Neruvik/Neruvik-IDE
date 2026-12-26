//! A program that `docker exec` starts in a container, and its end.
//!
//! Ending the client of `docker exec` leaves the program running, and Docker has no command that
//! ends it. So the program gets a variable that names the run, and a script finds the processes
//! that inherited it. Nothing is written in the container, and the program is started directly,
//! without a shell around it. Ending it needs `sh` and `/proc` there, which [`ready`] looks for
//! before anything is started.

use neruvik_plugin_sdk::targets::{Command, Outcome};
use neruvik_posix_target::process::{self, NO_DIRECTORY, NO_PROC};

/// The option of `docker exec` that marks a program with its run.
pub fn mark(run: &str) -> [String; 2] {
    ["-e".into(), process::mark(run)]
}

/// The command that ends the processes of a run. It fails when there are none: then the program
/// may be just starting.
#[must_use]
pub fn stop(exec: Command, run: &str) -> Command {
    exec.args(process::stop(run))
}

/// The same for when the client of the run has ended and cannot start it any more.
#[must_use]
pub fn cleanup(exec: Command, run: &str) -> Command {
    exec.args(process::cleanup(run))
}

/// How long `docker stop` waits before it kills, in seconds.
const GRACE: &str = "3";
/// How long a cleanup waits each time for a container that the engine still makes, in seconds.
/// A command that ends a program has eight.
const LATE: [&str; 2] = ["-3s", "-6s"];

/// The commands that stop and clean up a new container of one run, named `name`, with `docker`
/// being the command with its context.
///
/// A busy engine can make the container for a client that is gone already, seconds later, and
/// `docker stop` succeeds for one that was made and not started yet. So a stop first asks for the
/// processes of the container, which fails unless it runs, and the cleanup waits and removes, then
/// waits longer and removes again. No command of Docker ends as soon as a container appears: each
/// wait takes its time. A container that is kept is never removed, also when it could not be
/// stopped.
#[must_use]
pub fn new_container(docker: &Command, name: &str, remove: bool) -> (Vec<Command>, Vec<Command>) {
    let stop = docker.clone().args(["stop", "-t", GRACE, name]);
    if !remove {
        return (vec![stop], Vec::new());
    }
    let filter = format!("container={name}");
    let wait = |time| {
        docker
            .clone()
            .args(["events", "--until", time, "--filter", &filter])
    };
    let removal = docker.clone().args(["rm", "-f", "-v", name]);
    let cleanup = LATE
        .into_iter()
        .flat_map(|time| [wait(time), removal.clone()])
        .collect();
    let running = docker.clone().args(["top", name]);
    (vec![running, stop], cleanup)
}

/// Looks in the container for what a run needs: a shell, `/proc`, the user and the directory.
#[must_use]
pub fn ready(exec: Command, directory: &str) -> Command {
    exec.args(process::ready(directory))
}

/// Why a program cannot run in a container that is running.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lack {
    /// Without `sh` or `/proc` the program could not be ended.
    Shell,
    Directory,
    User,
    /// Something else, which the outcome tells.
    Other,
}

/// What [`ready`] found.
pub fn lack(outcome: &Outcome) -> Option<Lack> {
    match outcome {
        Outcome::Exited { code: Some(0), .. } => None,
        Outcome::Exited {
            code: Some(NO_DIRECTORY),
            ..
        } => Some(Lack::Directory),
        Outcome::Exited {
            code: Some(NO_PROC | 126 | 127),
            ..
        } => Some(Lack::Shell),
        // The exit code is 1, as for every refusal of the engine, which never translates them.
        Outcome::Exited { stderr, .. }
            if ["unable to find user", "unable to find group"]
                .iter()
                .any(|text| stderr.contains(text)) =>
        {
            Some(Lack::User)
        }
        _ => Some(Lack::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_comes_after_the_command_for_the_container() {
        let exec = || Command::new("docker").args(["exec", "app"]);
        for (command, none) in [(stop(exec(), "5f0c"), "1"), (cleanup(exec(), "5f0c"), "0")] {
            assert_eq!(command.args[..4], ["exec", "app", "sh", "-c"]);
            assert_eq!(command.args[5..], ["sh", "5f0c", none]);
        }
    }
}
