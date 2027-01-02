//! Ends the programs of a project or a window that is closed: all of them at the same time, and
//! without holding up the window.

use crate::dialog::{self, Surface};
use crate::workspace::{Job, JobEvent, JobResult};
use crate::{App, Closing, Context};
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

/// How long the window waits for all of them together. Ending a program in a target can take
/// more than ten seconds when its connection is slow.
const LIMIT: Duration = Duration::from_secs(20);
/// How often it looks whether they ended.
const PAUSE: Duration = Duration::from_millis(50);

/// Where the person goes from a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Close,
    Open(PathBuf),
}

/// Tells how a program ended, once it did.
pub(crate) type Ended = Box<dyn FnMut() -> Option<JobResult>>;

struct Program {
    name: String,
    ended: Ended,
}

#[derive(Default)]
pub(crate) struct Leaving {
    programs: Vec<Program>,
    /// When the window closes in any case.
    until: Option<Instant>,
}

/// Asks a job to end, and drops what it still writes.
fn end(job: Job) -> Ended {
    job.stop();
    Box::new(move || {
        loop {
            match job.events.try_recv() {
                Ok(JobEvent::Done(result)) => return Some(result),
                Ok(JobEvent::Output(_) | JobEvent::Errors(_)) => {}
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(JobResult::NoResult),
            }
        }
    })
}

impl Leaving {
    pub(crate) fn add(&mut self, name: String, ended: Ended) {
        self.programs.push(Program { name, ended });
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.programs.is_empty()
    }

    /// Forgets the programs that have ended. Returns those that may still run in their target.
    fn poll(&mut self) -> Vec<String> {
        let mut lost = Vec::new();
        self.programs.retain_mut(|program| {
            let result = (program.ended)();
            if result == Some(JobResult::MayRun) {
                lost.push(std::mem::take(&mut program.name));
            }
            result.is_none()
        });
        lost
    }

    /// Whether the window has waited long enough.
    fn is_over(&mut self) -> bool {
        let until = self.until.get_or_insert_with(|| Instant::now() + LIMIT);
        self.programs.is_empty() || Instant::now() >= *until
    }

    /// Waits for the end of all, but not longer than the window may.
    pub(crate) fn wait(&mut self) {
        self.poll();
        while !self.is_over() {
            std::thread::sleep(Duration::from_millis(10));
            self.poll();
        }
    }
}

impl App {
    /// The names of what the person runs: configurations, a command and tests.
    pub(crate) fn going(&self) -> Vec<String> {
        let runs = self
            .execution
            .runs
            .going()
            .map(crate::execution::Tab::title);
        let terminal = &self.execution.terminal;
        let command = terminal.is_active().then(|| {
            let command: String = terminal.label().chars().take(60).collect();
            t!("leaving.command", command = command).into_owned()
        });
        let tests = self.tests.running_tests();
        let tests = tests.map(|runner| t!("leaving.tests", name = runner.name()).into_owned());
        runs.chain(command).chain(tests).collect()
    }

    /// Whether something has to be ended before the window closes.
    pub(crate) fn has_programs(&self) -> bool {
        !self.going().is_empty() || self.tests.running().is_some() || !self.leaving.is_empty()
    }

    /// Asks every program to end. Nothing starts again.
    pub(crate) fn leave_programs(&mut self) {
        self.fix = None;
        for (name, job) in self.execution.leave() {
            self.leaving.add(name, end(job));
        }
        if let Some((name, ended)) = self.tests.leave() {
            self.leaving.add(name, ended);
        }
    }

    /// Ends every program and then closes the window.
    pub(crate) fn end_and_close(&mut self, ctx: &Context) {
        self.leave_programs();
        self.closing = Closing::Ending;
        self.poll_leaving(ctx);
    }

    pub(crate) fn poll_leaving(&mut self, ctx: &Context) {
        let lost = self.leaving.poll();
        if !lost.is_empty() {
            let names = lost.join(", ");
            self.status = t!("leaving.may_run", names = names).into_owned();
        }
        if self.closing != Closing::Ending {
            return;
        }
        if self.leaving.is_over() {
            self.closing = Closing::Allowed;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint_after(PAUSE);
        }
    }

    /// Says what the window waits for.
    pub(crate) fn ending_window(&self, ctx: &Context) {
        if self.closing != Closing::Ending {
            return;
        }
        let surface = Surface::new("programs-ending", 420.0).name(t!("leaving.title"));
        // It closes by itself, once the programs have ended.
        surface.sticky().show(ctx, (), |ui, _| {
            ui.horizontal(|ui| {
                ui.spinner();
                dialog::heading(ui, &t!("leaving.title"));
            });
            ui.add_space(6.0);
            let names = self.leaving.programs.iter();
            show_names(ui, names.map(|program| program.name.as_str()));
            None
        });
    }
}

/// Names below each other. Of many only the first ones, and how many more there are.
pub(crate) fn show_names<'a>(ui: &mut egui::Ui, names: impl Iterator<Item = &'a str>) {
    const MOST: usize = 8;
    let names: Vec<_> = names.collect();
    for name in names.iter().take(MOST) {
        ui.add(egui::Label::new(format!("• {name}")).truncate());
    }
    if names.len() > MOST {
        ui.label(t!("leaving.more", n = names.len() - MOST));
    }
}

#[cfg(test)]
mod tests;
