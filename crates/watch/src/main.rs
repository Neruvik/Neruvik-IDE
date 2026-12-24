//! The worker that watches the files of the open project.
mod tree;

use neruvik_plugin_api::EXECUTION;
use neruvik_plugin_sdk::runtime::{self, Plugin, Request, error, result};
use neruvik_watch::{Changes, NEXT, START, Start, Started, identity};
use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use tree::Tree;

/// Changes are told once nothing else changed for this long…
const QUIET: Duration = Duration::from_millis(100);
/// …but they never wait longer than this.
const LONGEST: Duration = Duration::from_secs(1);
/// With more paths than this, reading the project again is cheaper than listing them.
const MAX_ENTRIES: usize = 10_000;

enum Input {
    Event(notify::Result<notify::Event>),
    Ask(u64),
    Cancel(u64),
    /// Another watch replaces this one.
    End,
}

#[derive(Default)]
struct Worker {
    watch: Option<(u64, Sender<Input>)>,
}

impl Worker {
    fn end(&mut self) {
        if let Some((_, input)) = self.watch.take() {
            let _ = input.send(Input::End);
        }
    }
}

impl Plugin for Worker {
    fn request(&mut self, request: Request) -> io::Result<()> {
        match request.method.as_str() {
            START => {
                let Ok(start) = request.params::<Start>() else {
                    return error(request.id, -32602, "Invalid watch");
                };
                self.end();
                let (sender, input) = mpsc::channel();
                self.watch = Some((start.watch, sender.clone()));
                std::thread::Builder::new()
                    .name("watch".into())
                    .spawn(move || watch(request.id, start, sender, &input))
                    .map(|_| ())
            }
            NEXT => {
                let Ok(watch) = request.params::<u64>() else {
                    return error(request.id, -32602, "Invalid watch number");
                };
                let asked = self.watch.as_ref().is_some_and(|(current, input)| {
                    *current == watch && input.send(Input::Ask(request.id)).is_ok()
                });
                if asked {
                    return Ok(());
                }
                let ended = Changes {
                    ended: true,
                    ..Changes::default()
                };
                result(request.id, &ended)
            }
            _ => error(request.id, -32601, "Unknown watch method"),
        }
    }

    fn cancel(&mut self, id: u64) -> io::Result<()> {
        if let Some((_, input)) = &self.watch {
            let _ = input.send(Input::Cancel(id));
        }
        Ok(())
    }

    fn shutdown(&mut self) -> io::Result<()> {
        self.end();
        Ok(())
    }
}

/// Runs one watch. Writing fails only when the IDE is gone, and the worker ends with it.
fn watch(id: u64, start: Start, sender: Sender<Input>, input: &Receiver<Input>) {
    let events = move |event| {
        let _ = sender.send(Input::Event(event));
    };
    let mut tree = match Tree::watch(start.root, start.skipped, events) {
        Ok(tree) => tree,
        Err(problem) => {
            let _ = error(id, EXECUTION, &problem.to_string());
            return;
        }
    };
    let started = Started {
        limited: tree.limited(),
    };
    if result(id, &started).is_err() {
        return;
    }
    let _ = answer(&mut tree, input);
}

/// Collects changes, and tells them when they are asked for and have settled.
fn answer(tree: &mut Tree, input: &Receiver<Input>) -> io::Result<()> {
    let mut changes = Changes::default();
    let mut asked = None;
    // When the first and the last of the collected changes came.
    let mut times: Option<(Instant, Instant)> = None;
    loop {
        let due = asked
            .and(times)
            .map(|(first, last)| (last + QUIET).min(first + LONGEST));
        let next = match due {
            Some(due) => input.recv_timeout(due.saturating_duration_since(Instant::now())),
            None => input.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(Input::Event(event)) => {
                if tree.note(event, &mut changes) {
                    let now = Instant::now();
                    times = Some((times.map_or(now, |(first, _)| first), now));
                    if changes.entries.len() > MAX_ENTRIES {
                        changes.entries.clear();
                        changes.rescan = true;
                    }
                }
            }
            Ok(Input::Ask(id)) => asked = Some(id),
            Ok(Input::Cancel(id)) => {
                asked.take_if(|asked| *asked == id);
            }
            Ok(Input::End) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(id) = asked {
                    changes.ended = true;
                    result(id, &changes)?;
                }
                return Ok(());
            }
            Err(RecvTimeoutError::Timeout) => {
                times = None;
                let mut told = std::mem::take(&mut changes);
                tree.settle(&mut told);
                if let Some(id) = asked.take() {
                    result(id, &told)?;
                }
            }
        }
    }
}

fn main() -> io::Result<()> {
    runtime::serve(&identity(), &mut Worker::default())
}
