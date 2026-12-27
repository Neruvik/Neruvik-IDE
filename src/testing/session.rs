//! Runs the programs of a runner on a thread of its own, reads what they write and tells the
//! results as they come. The thread that draws only takes them.

use super::explorer::Place;
use super::runner::{Call, Ending, Pick, Project, Reader, Runner, Stream};
use super::{Found, tail};
use crate::run_targets::engine::Invocation;
use crate::run_targets::{Cancel, Launcher};
use crate::workspace::{self, Job, JobEvent, JobResult, Step};
use egui::Context;
use neruvik_plugin_api::targets::Directory;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// How long closing the window waits for tests in another place to end.
const END_WAIT: Duration = Duration::from_secs(10);
/// The same for tests on this computer.
const END_WAIT_HERE: Duration = Duration::from_secs(3);
/// How often a stop is looked for.
const PAUSE: Duration = Duration::from_millis(40);

/// What to do.
pub(super) enum Work {
    List,
    /// Run these tests, or all without any.
    Run(Vec<Pick>),
}

pub(super) struct Order {
    pub runner: Runner,
    pub work: Work,
    pub place: Place,
    pub launcher: Launcher,
    pub variables: BTreeMap<String, String>,
    pub version: Option<(u32, u32)>,
}

pub(super) enum Update {
    /// The command that runs, when the target made it.
    Command(String),
    /// The program runs, so what its target needed was started.
    Started,
    Found(Vec<Found>),
    Ended(JobResult, Box<Ending>),
}

/// Tests that are being listed or run. Dropping it stops them.
pub(super) struct Session {
    updates: Receiver<Update>,
    cancel: Cancel,
    elsewhere: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

impl Session {
    pub(super) fn start(order: Order, ctx: &Context) -> Self {
        let (sender, updates) = mpsc::channel();
        let cancel = Cancel::default();
        let elsewhere = matches!(order.place, Place::Target(_));
        let (cancelled, ctx) = (cancel.clone(), ctx.clone());
        let tools = workspace::tools_dir();
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let (result, ending) = order.follow(&cancelled, &sender, &ctx);
            let _ = sender.send(Update::Ended(result, Box::new(ending)));
            ctx.request_repaint();
        });
        Self {
            updates,
            cancel,
            elsewhere,
        }
    }

    /// The next thing that happened.
    pub(super) fn next(&self) -> Option<Update> {
        match self.updates.try_recv() {
            Ok(update) => Some(update),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Update::Ended(JobResult::NoResult, Box::default()))
            }
        }
    }

    /// Ends the program, also in its target. The end is told as usual.
    pub(super) fn stop(&self) {
        self.cancel.set();
    }

    /// Ends the program before the window closes.
    pub(super) fn end(self) {
        self.stop();
        let wait = if self.elsewhere {
            END_WAIT
        } else {
            END_WAIT_HERE
        };
        let limit = Instant::now() + wait;
        let left = || limit.saturating_duration_since(Instant::now());
        while let Ok(update) = self.updates.recv_timeout(left()) {
            if matches!(update, Update::Ended(..)) {
                return;
            }
        }
    }
}

impl Order {
    fn follow(
        &self,
        cancel: &Cancel,
        updates: &Sender<Update>,
        ctx: &Context,
    ) -> (JobResult, Ending) {
        let project = Project {
            root: self.launcher.root.clone(),
            version: self.version,
            temporary: match self.place {
                Place::Local => std::env::temp_dir().to_string_lossy().into_owned(),
                Place::Target(_) => "/tmp".into(),
            },
        };
        let kit = self.runner.kit();
        let calls = match &self.work {
            Work::List => vec![kit.list(&project)],
            Work::Run(picks) => kit.run(&project, picks),
        };
        let mut result = JobResult::NoResult;
        let mut all = Ending {
            whole: true,
            ..Ending::default()
        };
        let mut problems = Vec::new();
        for call in calls {
            let reader = match self.work {
                Work::List => kit.list_reader(&project),
                Work::Run(_) => kit.run_reader(&project),
            };
            let job = workspace::run_apart(vec![self.step(call)], ctx);
            let (one, ending) = watch(&job, reader, cancel, updates);
            all.whole &= ending.whole && !cancel.is_set();
            all.found.extend(ending.found);
            problems.extend(ending.problem);
            all.note = ending.note.or(all.note);
            all.said.push_str(&ending.said);
            all.version = ending.version.or(all.version);
            // Failed tests of one part do not keep the others from running.
            let go_on = matches!(one, JobResult::Exited(_));
            if !go_on || !matches!(result, JobResult::Exited(status) if !status.success()) {
                result = one;
            }
            if !go_on || cancel.is_set() {
                break;
            }
        }
        problems.dedup();
        all.problem = (!problems.is_empty()).then(|| tail(&problems.join("\n\n"), 12_000).into());
        (result, all)
    }

    fn step(&self, call: Call) -> Step {
        match &self.place {
            Place::Local => {
                let mut command = workspace::tool(&call.program);
                command
                    .args(call.args)
                    .current_dir(&self.launcher.root)
                    .envs(&self.variables);
                Step::from((None, command))
            }
            Place::Target(target) => {
                let invocation = Invocation {
                    program: call.program,
                    args: call.args,
                    directory: Directory::Project(".".into()),
                    variables: self.variables.clone(),
                };
                self.launcher.step(target, invocation)
            }
        }
    }
}

/// Follows one program to its end.
fn watch(
    job: &Job,
    mut reader: Box<dyn Reader>,
    cancel: &Cancel,
    updates: &Sender<Update>,
) -> (JobResult, Ending) {
    let mut stopping = false;
    let mut started = false;
    let mut notice = String::new();
    let result = loop {
        if cancel.is_set() && !stopping {
            stopping = true;
            job.stop();
        }
        let (stream, text) = match job.events.recv_timeout(PAUSE) {
            Ok(JobEvent::Output(text)) => (Stream::Output, text),
            Ok(JobEvent::Errors(text)) => (Stream::Errors, text),
            Ok(JobEvent::Done(result)) => break result,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break JobResult::NoResult,
        };
        // Neruvik's own lines, such as the command that a target made.
        if let Some(line) = text
            .strip_prefix("› ")
            .filter(|_| !started && job.elsewhere)
        {
            let _ = updates.send(Update::Command(line.trim_end().to_owned()));
            continue;
        }
        if stopping && text.starts_with("\n› ") {
            notice = text;
            continue;
        }
        if !started {
            started = true;
            let _ = updates.send(Update::Started);
        }
        let found = reader.read(stream, &text);
        if !found.is_empty() {
            let _ = updates.send(Update::Found(found));
        }
    };
    let mut ending = reader.end(&result);
    if !notice.is_empty() {
        ending.problem = Some(notice.trim().trim_start_matches("› ").to_owned());
    }
    (result, ending)
}
