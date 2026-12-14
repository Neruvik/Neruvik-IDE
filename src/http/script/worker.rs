//! The script worker: the same program as the editor, started with [`FLAG`], that does
//! nothing but run [`Job`]s. It has no window, shares no memory with the editor, and ends on
//! its own when it has nothing to do or when the editor goes away.
//!
//! The editor writes one JSON [`Job`] per line to its standard input and reads one JSON
//! [`Report`] per line, behind [`MARK`], from its standard output. A line without the mark is
//! noise and ignored.

use super::{
    engine,
    protocol::{Failure, Job, Report},
};
use std::{
    io::{BufRead as _, Write as _},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    time::Duration,
};

/// The command-line flag that makes the program a worker.
pub const FLAG: &str = "--http-script-worker";

/// What starts every line of a report.
pub const MARK: &str = "@@neruvik-http-script@@ ";

/// How long a worker waits for a job before it ends. The editor starts a new one when needed.
const IDLE: Duration = Duration::from_secs(60);

/// Runs jobs until there is none to wait for; returns the process's exit code.
pub fn main() -> i32 {
    limit_process();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
        // The editor closed the pipe: dropping the sender ends the worker.
    });
    let mut out = std::io::stdout().lock();
    while let Ok(line) = receiver.recv_timeout(IDLE) {
        let report = match serde_json::from_str::<Job>(&line) {
            Ok(job) => catch_unwind(AssertUnwindSafe(|| engine::execute(&job)))
                .unwrap_or_else(|_| failed("the script engine stopped unexpectedly")),
            Err(error) => failed(&format!("the job could not be read: {error}")),
        };
        let text = serde_json::to_string(&report).unwrap_or_default();
        if writeln!(out, "{MARK}{text}")
            .and_then(|()| out.flush())
            .is_err()
        {
            break;
        }
    }
    0
}

fn failed(message: &str) -> Report {
    Report {
        error: Some(Failure {
            kind: "InternalError".into(),
            message: message.into(),
            ..Failure::default()
        }),
        ..Report::default()
    }
}

/// What the operating system enforces whatever the engine does: no core dumps, a ceiling on
/// the processor time of one worker, and on Linux a ceiling on its address space.
#[cfg(unix)]
fn limit_process() {
    macro_rules! set {
        ($resource:expr, $limit:expr) => {{
            let value = libc::rlimit {
                rlim_cur: $limit,
                rlim_max: $limit,
            };
            // SAFETY: `value` is a valid rlimit and outlives the call.
            unsafe { libc::setrlimit($resource, &raw const value) };
        }};
    }
    set!(libc::RLIMIT_CORE, 0);
    set!(libc::RLIMIT_CPU, 300);
    #[cfg(target_os = "linux")]
    set!(libc::RLIMIT_AS, 2 * 1024 * 1024 * 1024);
}

#[cfg(not(unix))]
fn limit_process() {}
