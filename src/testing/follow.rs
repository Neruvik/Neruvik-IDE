//! The tests of a run configuration. Its command runs as it is configured, with what the report
//! of its tests needs, and its output goes two ways: to a [`Reader`], which finds the results,
//! and through a [`Screen`] to the console.

use super::run::RunTests;
use super::runner::{Call, Kit, Pick, Project, Runner, Screen, Stream};
use super::session::{PAUSE, Telling, Update, Whole};
use crate::output_links::Escapes;
use crate::run_targets::Cancel;
use crate::workspace::{self, Job, JobEvent, JobResult, RunConfig, Step};
use egui::Context;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender};

/// How the command of a configuration is followed.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub runner: Runner,
    project: Project,
    /// The command that the person configured, for the console.
    line: String,
    calls: Vec<Call>,
}

/// Looks whether a configuration runs tests. It reads the settings of the project, but no more.
pub(crate) fn plan(root: &Path, config: &RunConfig, picks: &[Pick]) -> Option<Plan> {
    let args = crate::runs::split_args(&config.args).ok()?;
    let command = Call {
        program: config.program.trim().to_owned(),
        args,
    };
    let directory = Path::new(config.directory.trim());
    let project = Project {
        // One in a target that is not in the project has no settings here.
        root: if directory.is_absolute() || config.directory.starts_with('/') {
            root.to_path_buf()
        } else {
            root.join(directory)
        },
        ..Project::default()
    };
    Runner::all().find_map(|runner| {
        let calls = runner.kit().follow(&project, &command, picks)?;
        let words: Vec<_> = std::iter::once(&command.program)
            .chain(&command.args)
            .cloned()
            .collect();
        Some(Plan {
            runner,
            project: project.clone(),
            line: crate::runs::command_line(&words),
            calls,
        })
    })
}

impl Plan {
    /// The configurations to start, one after another, whatever the results of the first ones.
    /// The step before the program comes once.
    pub(crate) fn configs(&self, config: &RunConfig) -> Vec<RunConfig> {
        let calls = self.calls.iter().enumerate();
        calls
            .map(|(index, call)| {
                let args = call.args.iter().map(|arg| crate::runs::quote(arg));
                RunConfig {
                    program: call.program.clone(),
                    args: args.collect::<Vec<_>>().join(" "),
                    before: if index == 0 {
                        config.before.clone()
                    } else {
                        String::new()
                    },
                    ..config.clone()
                }
            })
            .collect()
    }

    /// Starts the steps of each of these configurations.
    pub(crate) fn start(
        self,
        programs: Vec<Vec<Step>>,
        elsewhere: bool,
        ctx: &Context,
    ) -> (Job, RunTests) {
        let (updates, results) = mpsc::channel();
        let tests = RunTests::new(self.runner, results);
        let repaint = ctx.clone();
        let job = workspace::relay(elsewhere, ctx, move |events, cancel| {
            let mut following = Following {
                plan: &self,
                console: events,
                updates: &updates,
                cancel,
                ctx: &repaint,
            };
            let mut whole = Whole::default();
            for (steps, call) in programs.into_iter().zip(&self.calls) {
                if !following.program(steps, call, &mut whole) || cancel.is_set() {
                    break;
                }
            }
            let (result, ending) = whole.end(cancel);
            let _ = updates.send(Update::Ended(result.clone(), Box::new(ending)));
            result
        });
        (job, tests)
    }
}

struct Following<'f> {
    plan: &'f Plan,
    console: &'f SyncSender<JobEvent>,
    updates: &'f Sender<Update>,
    cancel: &'f Cancel,
    ctx: &'f Context,
}

impl Following<'_> {
    /// Runs the steps before the tests, and then the tests. Returns whether another program of
    /// the plan may follow.
    fn program(&mut self, mut steps: Vec<Step>, call: &Call, whole: &mut Whole) -> bool {
        let Some(tests) = steps.pop() else {
            return false;
        };
        for step in steps {
            let result = self.follow(step, None);
            if !result.success() || self.cancel.is_set() {
                whole.add(result, super::runner::Ending::default());
                return false;
            }
        }
        let kit = self.plan.runner.kit();
        let mut reading = Reading {
            kit,
            line: &self.plan.line,
            telling: Telling::new(kit.run_reader(&self.plan.project), self.updates),
            screen: kit.screen(call),
            escapes: [Escapes::default(), Escapes::default()],
        };
        let result = self.follow(tests, Some(&mut reading));
        self.show(reading.screen.end());
        let ending = reading.telling.end(&result);
        whole.add(result, ending)
    }

    fn show(&self, text: String) {
        if !text.is_empty() {
            let _ = self.console.send(JobEvent::Output(text));
            self.ctx.request_repaint();
        }
    }

    fn follow(&self, step: Step, mut reading: Option<&mut Reading<'_>>) -> JobResult {
        let job = workspace::run_apart(vec![step], self.ctx);
        let mut stopping = false;
        let mut first = true;
        loop {
            if self.cancel.is_set() && !stopping {
                stopping = true;
                job.stop();
            }
            let (stream, text) = match job.events.recv_timeout(PAUSE) {
                Ok(JobEvent::Output(text)) => (Stream::Output, text),
                Ok(JobEvent::Errors(text)) => (Stream::Errors, text),
                Ok(JobEvent::Done(result)) => return result,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return JobResult::NoResult,
            };
            // Neruvik's own line with the command comes before all others.
            let own = std::mem::take(&mut first) && text.starts_with("› ");
            match &mut reading {
                Some(reading) if own => self.show(reading.command(text)),
                Some(reading) => self.show(reading.read(stream, &text)),
                None => self.show(text),
            }
        }
    }
}

/// Reads the output of the tests.
struct Reading<'r> {
    kit: &'static dyn Kit,
    line: &'r str,
    telling: Telling<'r>,
    screen: Box<dyn Screen>,
    /// A project can ask for colors, and then names of tests have them.
    escapes: [Escapes; 2],
}

impl Reading<'_> {
    fn command(&self, text: String) -> String {
        if self.kit.shows_command() {
            text
        } else {
            format!("› {}\n", self.line)
        }
    }

    fn read(&mut self, stream: Stream, text: &str) -> String {
        let escapes = match stream {
            Stream::Output => &mut self.escapes[0],
            Stream::Errors => &mut self.escapes[1],
        };
        let plain = escapes.clean(text);
        self.telling.read(stream, &plain);
        self.screen.show(stream, &plain)
    }
}

#[cfg(test)]
mod tests;
