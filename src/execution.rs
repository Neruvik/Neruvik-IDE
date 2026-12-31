//! The programs that the person runs, the history of the Terminal panel and the agent's turns.

mod console;
mod tabs;

pub(crate) use console::{Console, State};
pub(crate) use tabs::{Key, Restart, RunId, Runs, Start, Started, Tab};

use super::{Job, JobEvent, JobResult, PathBuf, TryRecvError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    Terminal,
    Output,
}

/// The programs that the person started: one command of the Terminal panel at a time, and any
/// number of runs, each with its own output.
#[derive(Default)]
pub struct Execution {
    pub terminal: Console,
    pub(crate) runs: Runs,
    /// Who takes output first in the next frame.
    turn: usize,
}

/// A program that ended.
pub(crate) struct Finished {
    /// Which run it was; none is the command of the Terminal panel.
    pub run: Option<RunId>,
    pub result: JobResult,
    /// The person stopped it.
    pub stopped: bool,
}

/// How many pieces of output, of 4 KB at most, one frame takes from all programs together.
const EVENTS: usize = 64;

impl Execution {
    /// Takes what the programs wrote since the last frame. Their share of a frame is bounded, so
    /// that many noisy ones do not hold it up; what is left waits for the next one.
    pub(crate) fn poll(&mut self, ctx: &egui::Context) -> Vec<Finished> {
        let terminal = std::iter::once((None, &mut self.terminal));
        let runs = self
            .runs
            .consoles()
            .map(|(id, console)| (Some(id), console));
        let mut going: Vec<_> = terminal
            .chain(runs)
            .filter_map(|(id, console)| {
                console.poll_links();
                console.is_active().then_some((id, console))
            })
            .collect();
        let count = going.len();
        if count == 0 {
            return Vec::new();
        }
        self.turn = (self.turn + 1) % count;
        going.rotate_left(self.turn);
        let mut left = EVENTS;
        let mut finished = Vec::new();
        for (index, (run, console)) in going.into_iter().enumerate() {
            let share = left.div_ceil(count - index);
            let taken = console.poll(share);
            left -= taken.events;
            if taken.events == share {
                // A program that ended meanwhile asks for no more frames.
                ctx.request_repaint();
            }
            if let Some((result, stopped)) = taken.end {
                finished.push(Finished {
                    run,
                    result,
                    stopped,
                });
            }
        }
        finished
    }

    /// Hands over every program that is not at its end, with its name.
    pub(crate) fn leave(&mut self) -> Vec<(String, Job)> {
        let command = self.terminal.label().to_owned();
        let terminal = self.terminal.leave().map(|job| (command, job));
        terminal.into_iter().chain(self.runs.leave()).collect()
    }
}

const HISTORY_LIMIT: usize = 200;

#[derive(Default)]
pub struct History {
    entries: Vec<String>,
    cursor: Option<usize>,
    draft: String,
}

impl History {
    pub fn from_entries(mut entries: Vec<String>) -> Self {
        entries.retain(|entry| !entry.trim().is_empty());
        let skip = entries.len().saturating_sub(HISTORY_LIMIT);
        Self {
            entries: entries.split_off(skip),
            ..Self::default()
        }
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn push(&mut self, line: &str) {
        let line = line.trim();
        self.cursor = None;
        self.draft.clear();
        if line.is_empty() || self.entries.last().is_some_and(|last| last == line) {
            return;
        }
        self.entries.push(line.to_owned());
        if self.entries.len() > HISTORY_LIMIT {
            self.entries.remove(0);
        }
    }

    pub fn previous(&mut self, current: &str) -> Option<&str> {
        let index = match self.cursor {
            None if self.entries.is_empty() => return None,
            None => {
                self.draft = current.to_owned();
                self.entries.len() - 1
            }
            Some(0) => 0,
            Some(index) => index - 1,
        };
        self.cursor = Some(index);
        Some(&self.entries[index])
    }

    pub fn next(&mut self) -> Option<&str> {
        let index = self.cursor?;
        if index + 1 < self.entries.len() {
            self.cursor = Some(index + 1);
            Some(&self.entries[index + 1])
        } else {
            self.cursor = None;
            Some(&self.draft)
        }
    }
}

pub struct Attachment {
    pub path: PathBuf,
    pub text: String,
    pub first_line: usize,
    pub last_line: usize,
    pub database: bool,
}
pub struct AgentTurn {
    pub session: u32,
    pub prompt: String,
    pub attachment: Option<PathBuf>,
    pub purpose: crate::agent::Purpose,
    pub engine: &'static str,
    pub access: crate::agent::Access,
    pub answer: String,
    pub result: Option<JobResult>,
    /// Unfinished line of the agent's JSON event stream.
    pub pending: String,
    /// What the agent did so far: files read and changed, commands run.
    pub steps: Vec<crate::agent::Step>,
    pub started: std::time::Instant,
    /// How long it took, once it ended.
    pub took: Option<std::time::Duration>,
    /// The answer as it is drawn.
    pub shown: crate::preview::Answer,
    /// Session or thread id reported by the CLI, for resuming the conversation.
    pub thread: Option<String>,
    /// Tokens and cost the CLI reported when the run ended.
    pub usage: Option<crate::usage::Usage>,
    /// Pictures sent with the prompt.
    pub images: usize,
    /// Permission questions from the agent, not shown yet.
    pub asks: Vec<crate::permission::Ask>,
    /// The CLI sent its result: the conversation input can close.
    pub answered: bool,
}

impl AgentTurn {
    /// A turn not yet started, outside any conversation session.
    pub fn new(
        prompt: String,
        purpose: crate::agent::Purpose,
        engine: &'static str,
        access: crate::agent::Access,
    ) -> Self {
        Self {
            session: 0,
            prompt,
            attachment: None,
            purpose,
            engine,
            access,
            answer: String::new(),
            result: None,
            pending: String::new(),
            steps: Vec::new(),
            started: std::time::Instant::now(),
            took: None,
            shown: crate::preview::Answer::default(),
            thread: None,
            usage: None,
            images: 0,
            asks: Vec::new(),
            answered: false,
        }
    }
}

pub fn poll_job(job: &mut Option<Job>, log: &mut String) -> Option<JobResult> {
    take_events(job, log, EVENTS).1
}

/// Takes at most `most` events of a job. Returns how many there were, and how it ended.
fn take_events(job: &mut Option<Job>, log: &mut String, most: usize) -> (usize, Option<JobResult>) {
    let Some(events) = job.as_ref().map(|job| &job.events) else {
        return (0, None);
    };
    for taken in 0..most {
        let result = match events.try_recv() {
            Ok(JobEvent::Output(content) | JobEvent::Errors(content)) => {
                append_log(log, &content);
                continue;
            }
            Ok(JobEvent::Done(result)) => result,
            Err(TryRecvError::Disconnected) => JobResult::NoResult,
            Err(TryRecvError::Empty) => return (taken, None),
        };
        *job = None;
        return (taken, Some(result));
    }
    (most, None)
}

fn append_log(log: &mut String, content: &str) {
    log.push_str(content);
    if log.len() > 200_000 {
        let mut cut = log.len() - 150_000;
        while !log.is_char_boundary(cut) {
            cut += 1;
        }
        // A row without its beginning would name another file.
        let near = log.floor_char_boundary(cut + 4096);
        cut += log[cut..near].find('\n').map_or(0, |end| end + 1);
        log.drain(..cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;
    use egui::Context;

    /// Two programs that wrote more than one frame takes and ended before anybody looked.
    #[test]
    fn noisy_programs_share_a_frame_and_nothing_of_them_is_left_behind() {
        let ctx = Context::default();
        let mut execution = Execution::default();
        let config = |name: &str| crate::RunConfig {
            name: name.into(),
            ..crate::RunConfig::default()
        };
        let mut played = Vec::new();
        for name in ["one", "two"] {
            let (playing, job) = crate::workspace::Played::new(false);
            for index in 0..63 {
                playing.write(&format!("{name} {index}\n"));
            }
            playing.end(JobResult::Exited(std::process::ExitStatus::default()));
            let mut console = Console::default();
            console.start(job, "");
            let what = Started {
                key: Key::Script(name.into()),
                config: config(name),
                variables: std::collections::BTreeMap::new(),
                targets: Vec::new(),
            };
            execution.runs.open(what, console, (None, None), &[]);
            played.push(playing);
        }
        let mut finished = Vec::new();
        let mut frames = 0;
        // As in a window where nothing else happens: another frame only when it was asked for.
        loop {
            let output = crate::RunUiQuiet::run_ui_quiet(&ctx, egui::RawInput::default(), |_| {
                let rows = |execution: &Execution| {
                    let tabs = execution.runs.tabs().iter();
                    let rows = tabs.map(|tab| tab.console.log().lines().count());
                    rows.sum::<usize>()
                };
                let before = rows(&execution);
                finished.extend(execution.poll(&ctx).into_iter().map(|end| end.run));
                assert!(rows(&execution) - before <= EVENTS);
                frames += 1;
            });
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            if delay > std::time::Duration::ZERO {
                break;
            }
            assert!(frames < 50, "it asks for frames without an end");
        }
        assert_eq!(finished.len(), 2);
        assert!(frames >= 2);
        for tab in execution.runs.tabs() {
            let last = format!("{} 62", tab.title());
            assert_eq!(tab.console.log().lines().last(), Some(last.as_str()));
        }
    }

    #[test]
    fn history_walks_back_and_returns_to_the_draft() {
        let mut history = History::default();
        assert_eq!(history.previous("x"), None);
        history.push("cargo test");
        history.push("  ");
        history.push("git status");
        history.push("git status");
        assert_eq!(history.previous("car"), Some("git status"));
        assert_eq!(history.previous("ignored"), Some("cargo test"));
        assert_eq!(history.previous("ignored"), Some("cargo test"));
        assert_eq!(history.next(), Some("git status"));
        assert_eq!(history.next(), Some("car"));
        assert_eq!(history.next(), None);
        history.push("ls");
        assert_eq!(history.previous(""), Some("ls"));
    }

    #[test]
    fn terminal_history_survives_reopening_the_project() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(temp.path(), &ctx);
        app.command_history.push("make test");
        app.persist_session();
        let mut other = App::new(&ctx, None);
        other.recent_path = None;
        other.open_project(temp.path(), &ctx);
        assert_eq!(other.command_history.entries(), ["make test"]);
    }

    #[test]
    fn history_keeps_the_newest_entries() {
        let mut history = History::default();
        for index in 0..HISTORY_LIMIT + 5 {
            history.push(&index.to_string());
        }
        assert_eq!(history.entries.len(), HISTORY_LIMIT);
        assert_eq!(history.entries[0], "5");
        let restored = History::from_entries(
            std::iter::once(" ".to_owned())
                .chain((0..HISTORY_LIMIT + 2).map(|i| i.to_string()))
                .collect(),
        );
        assert_eq!(restored.entries().len(), HISTORY_LIMIT);
        assert_eq!(restored.entries()[0], "2");
    }
}
