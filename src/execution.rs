use super::{Job, JobEvent, JobResult, PathBuf, TryRecvError};
use crate::output_links::{Escapes, Links};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    Terminal,
    Output,
}

#[derive(Default)]
pub struct Execution {
    pub active: Option<(Stream, Job)>,
    pub finished: Option<(Stream, JobResult)>,
    terminal: String,
    output: String,
    escapes: Escapes,
    /// What the output leads to.
    links: Option<Links>,
    /// The person stopped a program that runs in another place, and it is being ended there.
    stopping: bool,
}

/// How long closing the window waits for a program in another place to end.
const END_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl Execution {
    pub fn log(&self, stream: Stream) -> &str {
        match stream {
            Stream::Terminal => &self.terminal,
            Stream::Output => &self.output,
        }
    }

    fn log_mut(&mut self, stream: Stream) -> &mut String {
        match stream {
            Stream::Terminal => &mut self.terminal,
            Stream::Output => &mut self.output,
        }
    }

    /// The output of the last run, with its links.
    pub(crate) fn linked_output(&mut self) -> (&str, Option<&mut Links>) {
        (&self.output, self.links.as_mut())
    }

    /// Starts a program of the project, whose output has links.
    pub(crate) fn start_run(&mut self, run: crate::runs::Run, label: &str) {
        self.escapes = Escapes::default();
        self.links = Some(run.links);
        self.start(Stream::Output, run.job, label);
    }

    pub fn start(&mut self, stream: Stream, job: Job, label: &str) {
        let log = self.log_mut(stream);
        if stream != Stream::Terminal {
            log.clear();
        }
        if !label.is_empty() {
            append_log(log, &format!("› {label}\n"));
        }
        self.active = Some((stream, job));
        self.stopping = false;
    }

    pub fn clear(&mut self, stream: Stream) {
        self.log_mut(stream).clear();
    }

    /// Ends the program. One in another place stays until it is ended there, or until this is
    /// called again.
    pub fn stop(&mut self) {
        if let Some((stream, job)) = &self.active
            && job.elsewhere
            && !self.stopping
        {
            job.stop();
            let stream = *stream;
            self.stopping = true;
            append_log(
                self.log_mut(stream),
                &format!("\n› {}\n", t!("targets.stop.stopping")),
            );
            return;
        }
        self.stopping = false;
        if let Some((stream, _job)) = self.active.take() {
            if let Some(links) = self.links.as_mut().filter(|_| stream == Stream::Output) {
                links.ended();
            }
            self.log_mut(stream)
                .push_str(&format!("\n{}\n", t!("job.stopped_sentence")));
        }
    }

    /// Ends the program before the window closes.
    pub fn end(&mut self) {
        let Some((_, job)) = self.active.take() else {
            return;
        };
        if job.elsewhere {
            job.stop();
            let limit = std::time::Instant::now() + END_WAIT;
            let left = || limit.saturating_duration_since(std::time::Instant::now());
            while let Ok(JobEvent::Output(_) | JobEvent::Errors(_)) =
                job.events.recv_timeout(left())
            {}
        }
    }

    pub fn poll(&mut self) {
        if let Some(links) = &mut self.links {
            links.poll();
        }
        if let Some((stream, job)) = self.active.take() {
            let mut active = Some(job);
            let mut content = String::new();
            let result = poll_job(&mut active, &mut content);
            if stream == Stream::Output && !content.is_empty() {
                content = self.escapes.clean(&content);
                if let Some(links) = &mut self.links {
                    links.started();
                }
            }
            append_log(self.log_mut(stream), &content);
            if let Some(result) = result {
                if let Some(links) = self.links.as_mut().filter(|_| stream == Stream::Output) {
                    links.ended();
                }
                let stopped = std::mem::take(&mut self.stopping);
                let log = self.log_mut(stream);
                if stopped {
                    append_log(log, &format!("\n{}\n", t!("job.stopped_sentence")));
                } else {
                    if !result.success() {
                        append_log(log, &format!("\n{result}\n"));
                    }
                    self.finished = Some((stream, result));
                }
            }
            self.active = active.map(|job| (stream, job));
        }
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
    pub steps: Vec<String>,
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
            thread: None,
            usage: None,
            images: 0,
            asks: Vec::new(),
            answered: false,
        }
    }
}

pub fn poll_job(job: &mut Option<Job>, log: &mut String) -> Option<JobResult> {
    let events = &job.as_ref()?.events;
    for _ in 0..64 {
        match events.try_recv() {
            Ok(JobEvent::Output(content) | JobEvent::Errors(content)) => append_log(log, &content),
            Ok(JobEvent::Done(result)) => {
                *job = None;
                return Some(result);
            }
            Err(TryRecvError::Disconnected) => {
                *job = None;
                return Some(JobResult::NoResult);
            }
            Err(TryRecvError::Empty) => break,
        }
    }
    None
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
    use crate::{App, workspace};
    use egui::Context;
    use std::collections::BTreeMap;
    use std::io;
    use std::time::{Duration, Instant};

    #[test]
    fn streams_preserve_separate_real_command_output() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut run = Execution::default();
        for (stream, token) in [
            (Stream::Terminal, "shell_result"),
            (Stream::Output, "task_result"),
        ] {
            let job = workspace::terminal(
                root.path(),
                &format!("echo {token}"),
                &BTreeMap::new(),
                &ctx,
            );
            run.start(stream, job, "");
            let deadline = Instant::now() + Duration::from_secs(5);
            while run.active.is_some() && Instant::now() < deadline {
                run.poll();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(run.active.is_none());
            assert_eq!(run.log(stream).trim(), token);
        }
        assert_eq!(run.log(Stream::Terminal).trim(), "shell_result");
        Ok(())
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
