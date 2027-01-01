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
/// How much longer for each target that it goes through, which has to be reached first.
const STEP_LIMIT: Duration = Duration::from_secs(4);
/// How long to wait for the client to end by itself once its program was ended.
const END_LIMIT: Duration = Duration::from_secs(2);
/// How long to wait for the rest of the output once the program has ended. A process that it left
/// behind can keep the pipe open.
const OUTPUT_GRACE: Duration = Duration::from_millis(300);

/// A command for this computer, with what it reads from its standard input.
pub struct Program {
    pub command: Command,
    pub input: String,
    /// It can write UTF-16LE.
    pub utf16: bool,
    /// The end of a long output counts, and not its beginning.
    pub tail: bool,
}

impl From<Command> for Program {
    fn from(command: Command) -> Self {
        Self {
            command,
            input: String::new(),
            utf16: false,
            tail: false,
        }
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

/// The commands that end a program, for each target that it goes through. The farthest is first.
#[derive(Default)]
pub(crate) struct Stops(pub Vec<Stop>);

/// What ends the part of a program that is in one target.
pub(crate) struct Stop {
    /// Run before the local client is ended.
    pub before: Vec<Program>,
    /// Run when one of them failed, once the client has ended and can start nothing more.
    pub after: Vec<Program>,
    /// How long each of them may take.
    pub limit: Duration,
}

/// How long a command that ends a program may take when it goes through this many targets.
pub(crate) fn stop_limit(through: usize) -> Duration {
    STOP_LIMIT + STEP_LIMIT * u32::try_from(through).unwrap_or(u32::MAX)
}

impl Stops {
    /// Ends the program and its local client. False when it may still be running elsewhere.
    pub(crate) fn run(self, client: &mut Child) -> bool {
        let mut failed = Vec::new();
        let mut ended = false;
        for stop in self.0 {
            // What closer targets run is only the client of the farther one. It is gone as well
            // when it ended by itself.
            if ended && ends(client) {
                break;
            }
            ended = true;
            for program in stop.before {
                ended &= succeeds(program, stop.limit);
            }
            if !ended {
                failed.push((stop.after, stop.limit));
            }
        }
        stop_process_tree(client);
        let mut stopped = true;
        for (cleanup, limit) in failed {
            stopped &= !cleanup.is_empty();
            for program in cleanup {
                stopped &= succeeds(program, limit);
            }
        }
        stopped
    }
}

/// Whether a client ends by itself within a moment.
fn ends(client: &mut Child) -> bool {
    let end = Instant::now() + END_LIMIT;
    while Instant::now() < end {
        if !matches!(client.try_wait(), Ok(None)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    false
}

/// Collects a stream up to the limit, and drops the rest or what came first.
fn collect(
    mut stream: impl Read + Send + 'static,
    tail: bool,
    ended: mpsc::Sender<()>,
) -> Arc<Mutex<Vec<u8>>> {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(count @ 1..) = stream.read(&mut buffer) {
            let mut kept = collected.lock().unwrap_or_else(PoisonError::into_inner);
            if tail {
                kept.extend_from_slice(&buffer[..count]);
                // Not for each piece, since the rest has to move.
                if kept.len() > 2 * MAX_OUTPUT {
                    // An even number, for UTF-16.
                    let cut = (kept.len() - MAX_OUTPUT) & !1;
                    kept.drain(..cut);
                }
            } else {
                let room = MAX_OUTPUT.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..count.min(room)]);
            }
        }
        let _ = ended.send(());
    });
    kept
}

fn text(bytes: &Mutex<Vec<u8>>, utf16: bool, tail: bool) -> String {
    let bytes = bytes.lock().unwrap_or_else(PoisonError::into_inner);
    let mut text = if utf16 && is_wide(&bytes) {
        wide(&bytes)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // Replacement characters take more room than the bytes they stand for.
    if tail {
        let cut = text.len().saturating_sub(MAX_OUTPUT);
        text.drain(..text.ceil_char_boundary(cut));
    } else {
        text.truncate(text.floor_char_boundary(MAX_OUTPUT));
    }
    text
}

/// Whether bytes are UTF-16LE: they start with its mark, or end a line as it does. Zero bytes
/// alone do not tell it, because a program can separate the parts of its output with them.
fn is_wide(bytes: &[u8]) -> bool {
    let (units, _) = bytes.as_chunks::<2>();
    bytes.starts_with(&[0xff, 0xfe]) || units.contains(&[b'\n', 0])
}

/// Reads UTF-16LE, with or without its mark.
fn wide(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    char::decode_utf16(units)
        .skip_while(|unit| matches!(unit, Ok('\u{feff}')))
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Runs a command to its end, or ends it at the deadline or when the work is cancelled.
pub(crate) fn capture(runnable: Runnable, timeout: Duration, cancel: &Cancel) -> Outcome {
    let Runnable { program, stops } = runnable;
    let Program {
        mut command,
        input,
        utf16,
        tail,
    } = program;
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
    let stdout = child
        .stdout
        .take()
        .map(|out| collect(out, tail, ended.clone()));
    let stderr = child.stderr.take().map(|out| collect(out, tail, ended));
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
    let output = |bytes: Option<Arc<Mutex<Vec<u8>>>>| {
        bytes.map_or_default(|bytes| text(&bytes, utf16, tail))
    };
    Outcome::Exited {
        code: status.code(),
        stdout: output(stdout),
        stderr: output(stderr),
    }
}

/// Whether a command that ends a program does it before the deadline.
fn succeeds(program: Program, limit: Duration) -> bool {
    let runnable = Runnable {
        program,
        stops: Stops::default(),
    };
    let outcome = capture(runnable, limit, &Cancel::default());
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
        let mut end = sh(&format!("{script}; echo end"));
        end.program.tail = true;
        let outcome = capture(end, LONG, &Cancel::default());
        let output = outcome.output().unwrap_or_default();
        assert_eq!(output.len(), MAX_OUTPUT);
        assert!(output.ends_with("xend\n"));
    }

    #[test]
    fn utf16_is_read_where_a_command_says_so() {
        let text = "Ubuntu-24.04\r\nZa\u{17c}\u{f3}\u{142}\u{107} 😀\r\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let marked = [&[0xff, 0xfe][..], &bytes].concat();
        for bytes in [bytes.clone(), marked] {
            assert_eq!(super::text(&Mutex::new(bytes), true, false), text);
        }
        // Without a zero byte it is UTF-8, as newer programs write.
        let plain = Mutex::new(text.as_bytes().to_vec());
        assert_eq!(super::text(&plain, true, false), text);
        assert_ne!(super::text(&Mutex::new(bytes), false, false), text);
        let separated = Mutex::new(b"a\0bc\0\n".to_vec());
        assert_eq!(super::text(&separated, true, false), "a\0bc\0\n");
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
            let stops = Stops(vec![Stop {
                before: vec![sh(stop).program],
                after: if repaired { vec![after] } else { vec![] },
                limit: LONG,
            }]);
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
    fn a_closer_target_is_only_asked_when_its_client_did_not_end_by_itself() {
        let directory = tempfile::tempdir().expect("a directory");
        let mark = |name: &str| directory.path().join(name);
        let touch = |name: &str| format!("touch '{}'", mark(name).display());
        // The client of the closer target ends once the program in the farther one has.
        let run = |far: &str, close: &str, waits: &str| {
            let script = format!(
                "until [ -e '{}' ]; do sleep 0.02; done",
                mark(waits).display()
            );
            let mut client = sh(&script).program.command;
            workspace::own_group(&mut client);
            let mut client = client.spawn().expect("a client");
            let stop = |name: &str, script: &str| Stop {
                before: vec![sh(&format!("{}; {script}", touch(name))).program],
                after: vec![sh(&touch(&format!("{name}-cleanup"))).program],
                limit: LONG,
            };
            let stops = Stops(vec![stop("far", far), stop("close", close)]);
            assert!(stops.run(&mut client));
            ["far-cleanup", "close", "close-cleanup"].map(|name| {
                let ran = mark(name).exists();
                let _ = std::fs::remove_file(mark(name));
                ran
            })
        };
        assert_eq!(run("true", "false", "far"), [false, false, false]);
        // It goes on, and ending it is not the affair of the farther target.
        assert_eq!(run("true", "false", "never"), [false, true, true]);
        assert_eq!(run("false", "true", "far"), [true, true, false]);
    }

    #[test]
    fn a_process_left_behind_does_not_hold_the_result() {
        let started = Instant::now();
        let outcome = capture(sh("echo done; sleep 9 &"), LONG, &Cancel::default());
        assert_eq!(outcome.output(), Some("done\n"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
