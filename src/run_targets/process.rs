//! Programs whose whole output a plugin or Neruvik needs, with a deadline.

use super::Cancel;
use crate::workspace::{self, stop_process_tree};
use neruvik_plugin_api::targets::{MAX_OUTPUT, Outcome};
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// How long one command that stops a program may take.
const STOP_LIMIT: Duration = Duration::from_secs(8);
/// How long to wait for the rest of the output once the program has ended. A process that it left
/// behind can keep the pipe open.
const OUTPUT_GRACE: Duration = Duration::from_millis(300);

/// A command for this computer, with what it reads from its standard input.
pub struct Program {
    pub command: Command,
    pub input: String,
}

impl From<Command> for Program {
    fn from(command: Command) -> Self {
        let input = String::new();
        Self { command, input }
    }
}

/// Writes the input of a program that was just started with [`stdin`], and closes it.
pub(crate) fn feed(child: &mut Child, input: String) {
    if let Some(mut pipe) = child.stdin.take() {
        // A thread, because the program may write before it reads. One that ends without reading
        // all of it is not at fault.
        std::thread::spawn(move || pipe.write_all(input.as_bytes()));
    }
}

/// The standard input for a program with this input: nothing when it is empty.
pub(crate) fn stdin(input: &str) -> Stdio {
    if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    }
}

/// A command on this computer, with those that end what it started elsewhere.
pub(crate) struct Runnable {
    pub program: Program,
    pub stops: Stops,
}

/// The commands that end a program in its target.
#[derive(Default)]
pub(crate) struct Stops {
    /// Run before the local client is ended, those of the farthest target first.
    pub before: Vec<Stop>,
    /// Run when one of them failed, once the client has ended and can start nothing more.
    pub after: Vec<Program>,
}

pub(crate) struct Stop {
    pub program: Program,
    /// Its target has a command in [`Stops::after`] that makes up for a failure.
    pub repaired: bool,
}

impl Stops {
    /// Ends the program and its local client. False when it may still be running elsewhere.
    pub(crate) fn run(self, client: &mut Child) -> bool {
        let (mut stopped, mut failed) = (true, false);
        for Stop { program, repaired } in self.before {
            let ended = succeeds(program);
            failed |= !ended;
            stopped &= ended || repaired;
        }
        stop_process_tree(client);
        if failed {
            for program in self.after {
                stopped &= succeeds(program);
            }
        }
        stopped
    }
}

/// Collects a stream up to the limit and reads the rest away.
fn collect(mut stream: impl Read + Send + 'static, ended: mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(count @ 1..) = stream.read(&mut buffer) {
            let mut kept = collected.lock().unwrap_or_else(PoisonError::into_inner);
            let room = MAX_OUTPUT.saturating_sub(kept.len());
            kept.extend_from_slice(&buffer[..count.min(room)]);
        }
        let _ = ended.send(());
    });
    kept
}

fn text(bytes: &Mutex<Vec<u8>>) -> String {
    let bytes = bytes.lock().unwrap_or_else(PoisonError::into_inner);
    // Replacement characters take more room than the bytes they stand for.
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    text.truncate(text.floor_char_boundary(MAX_OUTPUT));
    text
}

/// Runs a command to its end, or ends it at the deadline or when the work is cancelled.
pub(crate) fn capture(runnable: Runnable, timeout: Duration, cancel: &Cancel) -> Outcome {
    let Runnable { program, stops } = runnable;
    let Program { mut command, input } = program;
    if let Some(directory) = command.get_current_dir()
        && !directory.is_dir()
    {
        return Outcome::Failed {
            message: t!(
                "runs.error.directory_missing",
                directory = directory.display()
            )
            .into_owned(),
        };
    }
    workspace::own_group(&mut command);
    let spawned = command
        .env("NO_COLOR", "1")
        .stdin(stdin(&input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Outcome::NotFound,
        Err(error) => {
            return Outcome::Failed {
                message: error.to_string(),
            };
        }
    };
    feed(&mut child, input);
    let (ended, ends) = mpsc::channel();
    let stdout = child.stdout.take().map(|out| collect(out, ended.clone()));
    let stderr = child.stderr.take().map(|out| collect(out, ended));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline && !cancel.is_set() => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Ok(None) => {
                stops.run(&mut child);
                return Outcome::TimedOut;
            }
            Err(error) => {
                stop_process_tree(&mut child);
                return Outcome::Failed {
                    message: error.to_string(),
                };
            }
        }
    };
    let rest = Instant::now() + OUTPUT_GRACE;
    for _ in 0..2 {
        let _ = ends.recv_timeout(rest.saturating_duration_since(Instant::now()));
    }
    let output = |bytes: Option<Arc<Mutex<Vec<u8>>>>| bytes.map_or_default(|bytes| text(&bytes));
    Outcome::Exited {
        code: status.code(),
        stdout: output(stdout),
        stderr: output(stderr),
    }
}

/// Whether a command that ends a program does it before the deadline.
fn succeeds(program: Program) -> bool {
    let runnable = Runnable {
        program,
        stops: Stops::default(),
    };
    let outcome = capture(runnable, STOP_LIMIT, &Cancel::default());
    outcome.output().is_some()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Runnable {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        Runnable {
            program: command.into(),
            stops: Stops::default(),
        }
    }

    const LONG: Duration = Duration::from_secs(8);

    #[test]
    fn output_is_kept_up_to_the_limit() {
        let script = "echo out; echo err >&2; exit 3";
        assert_eq!(
            capture(sh(script), LONG, &Cancel::default()),
            Outcome::Exited {
                code: Some(3),
                stdout: "out\n".into(),
                stderr: "err\n".into(),
            }
        );
        let script = "head -c 400000 /dev/zero | tr '\\0' x";
        let outcome = capture(sh(script), LONG, &Cancel::default());
        assert_eq!(outcome.output().map(str::len), Some(MAX_OUTPUT));
    }

    #[test]
    fn a_program_reads_its_input_and_then_the_end() {
        let mut runnable = sh("cat; echo end");
        // More than fits into a pipe, so that the program and its input need each other.
        runnable.program.input = "input\n".repeat(20_000);
        let outcome = capture(runnable, LONG, &Cancel::default());
        let output = outcome.output().expect("it ends");
        assert!(output.starts_with("input\ninput\n") && output.ends_with("input\nend\n"));
        let mut deaf = sh("exec true");
        deaf.program.input = "x".repeat(1_000_000);
        let outcome = capture(deaf, LONG, &Cancel::default());
        assert_eq!(outcome.output(), Some(""));
    }

    #[test]
    fn a_missing_program_is_not_found() {
        let runnable = Runnable {
            program: Command::new("neruvik-no-such-program").into(),
            stops: Stops::default(),
        };
        let outcome = capture(runnable, LONG, &Cancel::default());
        assert_eq!(outcome, Outcome::NotFound);
    }

    #[test]
    fn a_deadline_and_a_cancel_end_the_program() {
        let started = Instant::now();
        let limit = Duration::from_millis(50);
        let outcome = capture(sh("sleep 30"), limit, &Cancel::default());
        assert_eq!(outcome, Outcome::TimedOut);
        let cancel = Cancel::default();
        cancel.set();
        assert_eq!(capture(sh("sleep 30"), LONG, &cancel), Outcome::TimedOut);
        assert!(started.elapsed() < LONG);
    }

    #[test]
    fn a_failed_stop_is_repaired_once_the_client_has_ended() {
        let directory = tempfile::tempdir().expect("a directory");
        let run = |stop: &str, repaired: bool, after: &str| {
            let mut client = sh("exec sleep 30").program.command;
            workspace::own_group(&mut client);
            let mut client = client.spawn().expect("a client");
            let gone = format!("! kill -0 {} 2>/dev/null && ", client.id());
            let after = sh(&format!("{gone}{after}")).program;
            let stops = Stops {
                before: vec![Stop {
                    program: sh(stop).program,
                    repaired,
                }],
                after: vec![after],
            };
            let stopped = stops.run(&mut client);
            assert!(client.try_wait().expect("a status").is_some());
            stopped
        };
        let ran = directory.path().join("ran");
        let touch = format!("touch '{}'", ran.display());
        assert!(run("true", true, &touch));
        assert!(!ran.exists(), "nothing to repair");
        assert!(run("false", true, &touch));
        assert!(ran.exists());
        assert!(!run("false", true, "false"));
        assert!(!run("false", false, "true"));
    }

    #[test]
    fn a_process_left_behind_does_not_hold_the_result() {
        let started = Instant::now();
        let outcome = capture(sh("echo done; sleep 9 &"), LONG, &Cancel::default());
        assert_eq!(outcome.output(), Some("done\n"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
