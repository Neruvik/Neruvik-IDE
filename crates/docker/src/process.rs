//! A program that `docker exec` starts in a container, and its end.
//!
//! Ending the client of `docker exec` leaves the program running, and Docker has no command that
//! ends it. So the program gets a variable that names the run, and `stop.sh` finds the processes
//! that inherited it. Nothing is written in the container, and the program is started directly,
//! without a shell around it. Ending it needs `sh` and `/proc` there, which [`ready`] looks for
//! before anything is started.

use neruvik_plugin_sdk::targets::{Command, Outcome};

/// The option of `docker exec` that marks a program with its run.
pub fn mark(run: &str) -> [String; 2] {
    ["-e".into(), format!("NERUVIK_RUN_{run}=1")]
}

/// Turns the script into one line, without its comments: some ways to a container, such as the
/// command line of Windows, do not keep line ends.
fn line(script: &str) -> String {
    let lines = script.lines().map(str::trim);
    let kept: Vec<&str> = lines
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    kept.join(" ")
}

/// Ends the processes of a run: first asks them to, and kills them after three seconds. `exec` is
/// the command that runs a program in the container, up to its name, as the user of the run.
/// `none` is the exit code when there is no process of the run.
fn end(exec: Command, run: &str, none: &str) -> Command {
    exec.args(["sh", "-c", &line(include_str!("stop.sh")), "sh", run, none])
}

/// The command that ends the processes of a run. It fails when there are none: then the program
/// may be just starting.
#[must_use]
pub fn stop(exec: Command, run: &str) -> Command {
    end(exec, run, "1")
}

/// The same for when the client of the run has ended and cannot start it any more.
#[must_use]
pub fn cleanup(exec: Command, run: &str) -> Command {
    end(exec, run, "0")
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

const NO_PROC: i32 = 70;
const NO_DIRECTORY: i32 = 71;

/// Looks in the container for what a run needs: a shell, `/proc`, the user and the directory.
#[must_use]
pub fn ready(exec: Command, directory: &str) -> Command {
    let script = format!(
        "[ -r /proc/uptime ] && [ -r /proc/self/stat ] || exit {NO_PROC}; \
         [ -z \"$1\" ] || cd \"$1\" 2>/dev/null || exit {NO_DIRECTORY}"
    );
    exec.args(["sh", "-c", &script, "sh", directory])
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
    fn the_script_is_one_line_without_comments() {
        let command = stop(Command::new("docker").args(["exec", "app"]), "5f0c");
        let script = &command.args[4];
        assert!(!script.contains(['\n', '#']) || !script.contains("# "));
        assert!(!script.contains('\n') && script.starts_with("mark=\"NERUVIK_RUN_$1=\";"));
        assert_eq!(command.args[5..], ["sh", "5f0c", "1"]);
        let command = cleanup(Command::new("docker"), "5f0c");
        assert_eq!(command.args.last().map(String::as_str), Some("0"));
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::*;
        use std::process::{Child, Command as Local, Stdio};
        use std::time::{Duration, Instant};

        /// Runs the script on this computer, whose processes look like those of a container.
        fn end_here(run: &str) -> Option<i32> {
            let command = end(Command::new("env"), run, "9");
            let status = Local::new("sh").args(&command.args[1..]).status();
            status.expect("sh").code()
        }

        fn start(run: &str, script: &str) -> Child {
            let [_, mark] = mark(run);
            let (name, value) = mark.split_once('=').expect("a variable");
            // In a session of its own, as Docker starts it.
            let mut command = Local::new("setsid");
            command.args(["sh", "-c", script]).env(name, value);
            command.stdout(Stdio::piped()).spawn().expect("sh")
        }

        /// The processes that run `sleep` for this many seconds.
        fn sleeping(seconds: &str) -> usize {
            let wanted = format!("sleep\0{seconds}\0");
            let entries = std::fs::read_dir("/proc").expect("/proc").flatten();
            entries
                .filter(|entry| {
                    std::fs::read(entry.path().join("cmdline"))
                        .is_ok_and(|line| line == wanted.as_bytes())
                })
                .count()
        }

        fn until(what: &str, mut reached: impl FnMut() -> bool) {
            let end = Instant::now() + Duration::from_secs(8);
            while !reached() {
                assert!(Instant::now() < end, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// Numbers of seconds that no other test or program sleeps for.
        fn seconds(run: &str) -> String {
            format!("86{}.{run}", std::process::id())
        }

        #[test]
        fn a_run_ends_with_children_in_other_sessions_and_leaves_other_runs() {
            let (one, two) = (seconds("1"), seconds("2"));
            // A child that has its own session, one that lost its parent, and one that lost the
            // mark but still has its parent.
            let script = |time: &str| {
                format!(
                    "setsid sh -c 'sleep {time} & wait' & (sleep {time} &); \
                     env -i sleep {time} & exec sleep {time}"
                )
            };
            let mut first = start("a1", &script(&one));
            let mut other = start("a2", &script(&two));
            until("both start", || sleeping(&one) == 4 && sleeping(&two) == 4);
            assert_eq!(end_here("a1"), Some(0));
            assert_eq!(sleeping(&one), 0);
            assert_eq!(sleeping(&two), 4, "the other run goes on");
            assert_eq!(end_here("a2"), Some(0));
            assert_eq!(sleeping(&two), 0);
            first.wait().expect("it ended");
            other.wait().expect("it ended");
        }

        #[test]
        fn a_session_that_something_else_leads_goes_on() {
            let (marked, other) = (seconds("5"), seconds("6"));
            let [_, mark] = mark("a5");
            let script = format!("env {mark} sleep {marked} & sleep {other} & wait");
            let mut leader = Local::new("setsid");
            let leader = leader.args(["sh", "-c", &script]).spawn();
            let mut leader = leader.expect("setsid");
            until("both start", || {
                sleeping(&marked) == 1 && sleeping(&other) == 1
            });
            assert_eq!(end_here("a5"), Some(0));
            assert_eq!((sleeping(&marked), sleeping(&other)), (0, 1));
            assert!(leader.try_wait().expect("a status").is_none());
            leader.kill().expect("the leader ends");
            leader.wait().expect("it ended");
            let left = ["-f", &format!("^sleep {other}$")];
            Local::new("pkill").args(left).status().expect("pkill");
        }

        #[test]
        fn a_program_that_does_not_obey_is_killed() {
            let time = seconds("3");
            let script = format!("trap '' TERM; sleep {time} & while :; do wait; done");
            let mut stubborn = start("a3", &script);
            until("it starts", || sleeping(&time) == 1);
            assert_eq!(end_here("a3"), Some(0));
            assert_eq!(sleeping(&time), 0);
            stubborn.wait().expect("it ended");
        }

        #[test]
        fn a_program_that_is_just_starting_is_waited_for() {
            let time = seconds("4");
            let stop = std::thread::spawn(|| end_here("a4"));
            std::thread::sleep(Duration::from_millis(400));
            let mut late = start("a4", &format!("exec sleep {time}"));
            assert_eq!(stop.join().expect("the script"), Some(0));
            late.wait().expect("it ended");
            assert_eq!(end_here("a4"), Some(9), "there is none now");
        }
    }
}
