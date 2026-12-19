//! The editor's side of the script worker: starts it when the first script needs it, talks
//! to it, ends it when it does not answer, and starts another the next time.
//!
//! Nothing runs while no script does: the worker exists only after a script ran, and ends by
//! itself after a minute of nothing to do.

use super::protocol::{Failure, Job, REPORT_MARKER, Report, Stop};
use std::{
    io::{BufRead as _, BufReader, Write as _},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Mutex,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::Duration,
};

/// How long past the sum of the limits the worker may take to answer before it is ended.
const GRACE: Duration = Duration::from_secs(3);

/// The one worker of the application, while there is one.
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

struct Worker {
    child: Child,
    stdin: ChildStdin,
    reports: Receiver<String>,
    #[cfg(windows)]
    _job: crate::language::windows::Job,
}

/// Why a job did not come back with a report.
enum Trouble {
    /// The worker is gone: it ended after being idle, or was ended from outside.
    Gone,
    /// It did not answer in time.
    Silent,
}

#[cfg(not(test))]
fn command() -> std::io::Result<Command> {
    let ide = std::env::current_exe()?;
    let directory = ide
        .parent()
        .ok_or_else(|| std::io::Error::other("IDE executable has no installation directory"))?;
    let directory = dunce::canonicalize(directory)?;
    let name = format!("neruvik-http-script{}", std::env::consts::EXE_SUFFIX);
    let executable = dunce::canonicalize(directory.join(name))?;
    if executable.parent() != Some(&directory) || !executable.is_file() {
        return Err(std::io::Error::other(
            "invalid HTTP script worker installation",
        ));
    }
    Ok(Command::new(executable))
}

/// In the tests the program is the test runner, which starts the worker through a test
/// that does nothing else, so that the tests need no separate binary.
#[cfg(test)]
fn command() -> std::io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args([
            "--exact",
            "http::script::tests::worker_entry",
            "--nocapture",
        ])
        .env("NERUVIK_HTTP_SCRIPT_WORKER", "1");
    Ok(command)
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let mut command = command()?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        let (mut child, job) = crate::language::windows::spawn(&mut command)?;
        #[cfg(not(windows))]
        let mut child = command.spawn()?;
        let missing = |what: &str| std::io::Error::other(format!("the worker has no {what}"));
        let stdin = child.stdin.take().ok_or_else(|| missing("input"))?;
        let stdout = child.stdout.take().ok_or_else(|| missing("output"))?;
        let (sender, reports) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(report) = line.strip_prefix(REPORT_MARKER)
                    && sender.send(report.to_owned()).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            reports,
            #[cfg(windows)]
            _job: job,
        })
    }

    fn exchange(&mut self, job: &Job) -> Result<Report, Trouble> {
        // A report left over from a job that was given up on is not the answer to this one.
        while self.reports.try_recv().is_ok() {}
        let line = serde_json::to_string(job).map_err(|_| Trouble::Gone)?;
        writeln!(self.stdin, "{line}")
            .and_then(|()| self.stdin.flush())
            .map_err(|_| Trouble::Gone)?;
        let wait =
            Duration::from_millis(job.limits.time_ms.saturating_add(job.limits.delay_ms)) + GRACE;
        match self.reports.recv_timeout(wait) {
            Ok(text) => serde_json::from_str(&text).map_err(|_| Trouble::Gone),
            Err(RecvTimeoutError::Timeout) => Err(Trouble::Silent),
            Err(RecvTimeoutError::Disconnected) => Err(Trouble::Gone),
        }
    }

    fn end(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn failure(kind: &str, message: String, stop: Option<Stop>) -> Report {
    Report {
        error: Some(Failure {
            kind: kind.into(),
            message,
            stop,
            ..Failure::default()
        }),
        ..Report::default()
    }
}

/// Runs `job` in the worker and waits for its report. Blocks; call it from a thread that is
/// not the interface's. A worker that ended since the last job is replaced and the job is
/// sent again.
pub fn run(job: &Job) -> Report {
    let mut slot = WORKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for attempt in 0..2 {
        if slot.is_none() {
            match Worker::start() {
                Ok(worker) => *slot = Some(worker),
                Err(error) => {
                    return failure(
                        "WorkerError",
                        t!("http.script.worker.start", error = error).into_owned(),
                        None,
                    );
                }
            }
        }
        let Some(worker) = slot.as_mut() else {
            continue;
        };
        match worker.exchange(job) {
            Ok(report) => return report,
            Err(Trouble::Gone) => {
                if let Some(worker) = slot.take() {
                    worker.end();
                }
                if attempt == 1 {
                    break;
                }
            }
            Err(Trouble::Silent) => {
                if let Some(worker) = slot.take() {
                    worker.end();
                }
                return failure(
                    "InterruptedError",
                    format!(
                        "the worker did not answer within {} ms and was ended",
                        job.limits.time_ms.saturating_add(job.limits.delay_ms)
                    ),
                    Some(Stop::Killed),
                );
            }
        }
    }
    failure(
        "WorkerError",
        t!("http.script.worker.gone").into_owned(),
        None,
    )
}

/// Ends the worker, when there is one. Used by tests that count processes.
#[cfg(test)]
pub fn stop() {
    let mut slot = WORKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(worker) = slot.take() {
        worker.end();
    }
}

/// The process id of the worker, when there is one.
#[cfg(test)]
pub fn pid() -> Option<u32> {
    let slot = WORKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    slot.as_ref().map(|worker| worker.child.id())
}
