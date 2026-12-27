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
use std::time::Duration;

/// How often a stop is looked for.
pub(super) const PAUSE: Duration = Duration::from_millis(40);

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
    /// How many tests the program will run.
    Count(usize),
    Ended(JobResult, Box<Ending>),
}

/// Tests that are being listed or run. Dropping it stops them.
pub(super) struct Session {
    updates: Receiver<Update>,
    cancel: Cancel,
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
        let (cancelled, ctx) = (cancel.clone(), ctx.clone());
        let tools = workspace::tools_dir();
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let (result, ending) = order.follow(&cancelled, &sender, &ctx);
            let _ = sender.send(Update::Ended(result, Box::new(ending)));
            ctx.request_repaint();
        });
        Self { updates, cancel }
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

    /// Ends the program, also in its target. Returns what tells its end.
    pub(super) fn leave(self) -> crate::leaving::Ended {
        self.stop();
        Box::new(move || {
            loop {
                if let Update::Ended(result, _) = self.next()? {
                    return Some(result);
                }
            }
        })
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
        let mut whole = Whole::default();
        for call in calls {
            let reader = match self.work {
                Work::List => kit.list_reader(&project),
                Work::Run(_) => kit.run_reader(&project),
            };
            let job = workspace::run_apart(vec![self.step(call)], ctx);
            let (one, ending) = watch(&job, reader, cancel, updates);
            if !whole.add(one, ending) || cancel.is_set() {
                break;
            }
        }
        whole.end(cancel)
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

/// The ends of several programs, put together.
pub(super) struct Whole {
    result: JobResult,
    ending: Ending,
    problems: Vec<String>,
}

impl Default for Whole {
    fn default() -> Self {
        Self {
            result: JobResult::NoResult,
            ending: Ending {
                whole: true,
                ..Ending::default()
            },
            problems: Vec::new(),
        }
    }
}

impl Whole {
    /// Adds the end of a program. Returns whether the next one may start: failed tests of one
    /// part do not keep the others from running.
    pub(super) fn add(&mut self, result: JobResult, ending: Ending) -> bool {
        let all = &mut self.ending;
        all.whole &= ending.whole;
        all.found.extend(ending.found);
        self.problems.extend(ending.problem);
        all.note = ending.note.or(all.note.take());
        all.said.push_str(&ending.said);
        all.version = ending.version.or(all.version);
        let go_on = matches!(result, JobResult::Exited(_));
        if !go_on || !matches!(self.result, JobResult::Exited(status) if !status.success()) {
            self.result = result;
        }
        go_on
    }

    pub(super) fn end(mut self, cancel: &Cancel) -> (JobResult, Ending) {
        self.ending.whole &= !cancel.is_set();
        self.problems.dedup();
        let problem = tail(&self.problems.join("\n\n"), 12_000).to_owned();
        self.ending.problem = Some(problem).filter(|problem| !problem.is_empty());
        (self.result, self.ending)
    }
}

/// Reads the output of one program, and tells what is in it.
pub(super) struct Telling<'s> {
    reader: Box<dyn Reader>,
    count: Option<usize>,
    updates: &'s Sender<Update>,
}

impl<'s> Telling<'s> {
    pub(super) fn new(reader: Box<dyn Reader>, updates: &'s Sender<Update>) -> Self {
        Self {
            reader,
            count: None,
            updates,
        }
    }

    pub(super) fn read(&mut self, stream: Stream, text: &str) {
        let found = self.reader.read(stream, text);
        if !found.is_empty() {
            let _ = self.updates.send(Update::Found(found));
        }
        let count = self.reader.count();
        if count != self.count
            && let Some(count) = count
        {
            let _ = self.updates.send(Update::Count(count));
        }
        self.count = count;
    }

    pub(super) fn end(self, result: &JobResult) -> Ending {
        self.reader.end(result)
    }
}

/// Follows one program to its end.
fn watch(
    job: &Job,
    reader: Box<dyn Reader>,
    cancel: &Cancel,
    updates: &Sender<Update>,
) -> (JobResult, Ending) {
    let mut telling = Telling::new(reader, updates);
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
        telling.read(stream, &text);
    };
    let mut ending = telling.end(&result);
    if !notice.is_empty() {
        ending.problem = Some(notice.trim().trim_start_matches("› ").to_owned());
    }
    (result, ending)
}
