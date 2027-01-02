//! The output of one program after another, with what became of the last one.

use super::{append_log, take_events};
use crate::output_links::{Escapes, Links};
use crate::workspace::{Job, JobResult};
use std::time::{Duration, Instant};

/// Where a program is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Running,
    /// It was asked to end, and has not yet.
    Stopping,
    Passed,
    Failed,
    Stopped,
}

#[derive(Default)]
pub struct Console {
    job: Option<Job>,
    label: String,
    log: String,
    escapes: Escapes,
    /// What the output leads to.
    links: Option<Links>,
    stopping: bool,
    result: Option<JobResult>,
    began: Option<Instant>,
    /// How long the last program ran.
    took: Option<Duration>,
}

/// What one look at a program gave.
pub(super) struct Taken {
    pub events: usize,
    /// How it ended, and whether the person stopped it.
    pub end: Option<(JobResult, bool)>,
}

impl Console {
    /// A console for a program of the project, whose output has links.
    pub(crate) fn of_run(job: Job, links: Links, label: &str) -> Self {
        let mut console = Self {
            links: Some(links),
            ..Self::default()
        };
        console.start(job, label);
        console
    }

    /// Follows a program. What the last one wrote stays above it.
    pub fn start(&mut self, job: Job, label: &str) {
        if !label.is_empty() {
            append_log(&mut self.log, &format!("› {label}\n"));
        }
        label.clone_into(&mut self.label);
        self.job = Some(job);
        self.stopping = false;
        self.result = None;
        self.began = Some(Instant::now());
        self.took = None;
    }

    /// How long the last program ran, or runs until now.
    pub(crate) fn time(&self) -> Option<Duration> {
        self.took.or_else(|| Some(self.began?.elapsed()))
    }

    pub fn log(&self) -> &str {
        &self.log
    }

    /// The output with its links.
    pub(crate) fn linked(&mut self) -> (&str, Option<&mut Links>) {
        (&self.log, self.links.as_mut())
    }

    /// What was started last.
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub fn clear(&mut self) {
        self.log.clear();
    }

    /// Whether the program, or what ends it, still runs.
    pub fn is_active(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn state(&self) -> State {
        match &self.result {
            _ if self.job.is_some() && self.stopping => State::Stopping,
            _ if self.job.is_some() => State::Running,
            Some(result) if result.success() => State::Passed,
            None | Some(JobResult::Stopped) => State::Stopped,
            Some(_) => State::Failed,
        }
    }

    /// Whether the program failed for a reason that can be in the project.
    pub(crate) fn blames_project(&self) -> bool {
        self.result.as_ref().is_some_and(|result| match result {
            JobResult::Exited(status) => !status.success(),
            JobResult::Failed(_) | JobResult::NoResult => true,
            JobResult::Stopped
            | JobResult::MayRun
            | JobResult::NotStarted(_)
            | JobResult::TargetFailed(_) => false,
        })
    }

    /// Asks the program to end, also in its target. It is active until it did.
    pub fn stop(&mut self) {
        let Some(job) = self.job.as_ref().filter(|_| !self.stopping) else {
            return;
        };
        job.stop();
        self.stopping = true;
        if job.elsewhere {
            let note = format!("\n› {}\n", t!("targets.stop.stopping"));
            append_log(&mut self.log, &note);
        }
    }

    /// Hands over the program. Nobody waits here for its end any more.
    pub(super) fn leave(&mut self) -> Option<Job> {
        let job = self.job.take()?;
        self.took = self.time();
        self.result = Some(JobResult::Stopped);
        Some(job)
    }

    pub(super) fn poll_links(&mut self) {
        if let Some(links) = &mut self.links {
            links.poll();
        }
    }

    /// Takes at most this many pieces of output.
    pub(super) fn poll(&mut self, most: usize) -> Taken {
        let mut content = String::new();
        let (events, result) = take_events(&mut self.job, &mut content, most);
        if let Some(links) = self.links.as_mut().filter(|_| !content.is_empty()) {
            content = self.escapes.clean(&content);
            links.started();
        }
        append_log(&mut self.log, &content);
        Taken {
            events,
            end: result.map(|result| self.finish(result)),
        }
    }

    fn finish(&mut self, result: JobResult) -> (JobResult, bool) {
        if let Some(links) = &mut self.links {
            links.ended();
        }
        self.took = self.time();
        let stopped = std::mem::take(&mut self.stopping);
        // It can have ended by itself a moment before.
        let ended = matches!(result, JobResult::Exited(_) | JobResult::Stopped);
        if stopped && ended {
            let note = format!("\n{}\n", t!("job.stopped_sentence"));
            append_log(&mut self.log, &note);
            self.result = Some(JobResult::Stopped);
        } else {
            // Its thread wrote already that it may still run.
            if !result.success() && result != JobResult::MayRun {
                append_log(&mut self.log, &format!("\n{result}\n"));
            }
            self.result = Some(result.clone());
        }
        (result, stopped)
    }
}

#[cfg(test)]
mod tests;
