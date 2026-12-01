use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Terminal,
    Output,
}

#[derive(Default)]
pub struct Execution {
    pub active: Option<(Stream, Job)>,
    pub finished: Option<(Stream, String)>,
    terminal: String,
    output: String,
}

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

    pub fn start(&mut self, stream: Stream, job: Job, label: &str) {
        let log = self.log_mut(stream);
        if stream != Stream::Terminal {
            log.clear();
        }
        if !label.is_empty() {
            append_log(log, &format!("› {label}\n"));
        }
        self.active = Some((stream, job));
    }

    pub fn clear(&mut self, stream: Stream) {
        self.log_mut(stream).clear();
    }

    pub fn stop(&mut self) {
        if let Some((stream, _job)) = self.active.take() {
            self.log_mut(stream).push_str("\nPrzerwano.\n");
        }
    }

    pub fn poll(&mut self) {
        if let Some((stream, job)) = self.active.take() {
            let mut active = Some(job);
            let log = self.log_mut(stream);
            if let Some(result) = poll_job(&mut active, log) {
                if !result.ends_with(": 0") {
                    append_log(log, &format!("\n{result}\n"));
                }
                self.finished = Some((stream, result));
            }
            self.active = active.map(|job| (stream, job));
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
    pub prompt: String,
    pub attachment: Option<PathBuf>,
    pub purpose: crate::agent::Purpose,
    pub engine: &'static str,
    pub access: crate::agent::Access,
    pub answer: String,
    pub result: Option<String>,
}

pub fn poll_job(job: &mut Option<Job>, log: &mut String) -> Option<String> {
    let events = &job.as_ref()?.events;
    for _ in 0..64 {
        match events.try_recv() {
            Ok(JobEvent::Output(content)) => append_log(log, &content),
            Ok(JobEvent::Done(result)) => {
                *job = None;
                return Some(result);
            }
            Err(TryRecvError::Disconnected) => {
                *job = None;
                return Some("Proces zakończył się bez wyniku.".into());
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
        log.drain(..cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
