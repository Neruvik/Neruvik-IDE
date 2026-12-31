//! What a project remembers about its runs: how the last ones ended and how long they took, what
//! is pinned, and what asks before it starts.

use crate::execution::{Key, State};
use crate::runs::Chosen;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

/// How many runs of one thing are kept.
const MOST_RUNS: usize = 8;
/// How many things have runs. More of them go, the ones that ran the longest ago first.
const MOST_NAMES: usize = 200;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Passed,
    Failed,
    Stopped,
}

/// A run that ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Past {
    /// When it ended, in seconds since 1970.
    pub at: i64,
    /// How long it took, in milliseconds.
    pub ms: u64,
    pub outcome: Outcome,
}

impl Past {
    pub(crate) fn took(&self) -> Duration {
        Duration::from_millis(self.ms)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Memory {
    /// By the name of what ran, the oldest first.
    runs: BTreeMap<String, Vec<Past>>,
    /// In the order in which they were pinned.
    pinned: Vec<String>,
    asks: Vec<String>,
}

/// The name under which something that runs is remembered.
pub(crate) fn name_of(key: &Key) -> String {
    match key {
        Key::Make(target) => format!("make:{target}"),
        Key::Script(path) => format!("file:{path}"),
        Key::Config(Chosen { name, detected }) => match detected {
            Some(detected) => format!("detected:{detected}"),
            None => format!("config:{name}"),
        },
    }
}

/// Takes `name` out of the list, or puts it at its end.
fn toggle(list: &mut Vec<String>, name: &str) {
    if let Some(at) = list.iter().position(|other| other == name) {
        list.remove(at);
    } else {
        list.push(name.to_owned());
    }
}

impl Memory {
    /// The last runs, the oldest first.
    pub(crate) fn of(&self, name: &str) -> &[Past] {
        self.runs.get(name).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn add(&mut self, name: String, at: i64, took: Duration, state: State) {
        let outcome = match state {
            State::Passed => Outcome::Passed,
            State::Failed => Outcome::Failed,
            State::Stopped => Outcome::Stopped,
            State::Running | State::Stopping => return,
        };
        let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
        let runs = self.runs.entry(name).or_default();
        runs.push(Past { at, ms, outcome });
        let more = runs.len().saturating_sub(MOST_RUNS);
        runs.drain(..more);
        while self.runs.len() > MOST_NAMES {
            let last = |runs: &[Past]| runs.last().map(|past| past.at);
            let oldest = self.runs.iter().min_by_key(|(_, runs)| last(runs));
            let Some(oldest) = oldest.map(|(name, _)| name.clone()) else {
                break;
            };
            self.runs.remove(&oldest);
        }
    }

    /// The place among the pinned ones.
    pub(crate) fn pinned(&self, name: &str) -> Option<usize> {
        self.pinned.iter().position(|other| other == name)
    }

    pub(crate) fn pin(&mut self, name: &str) {
        toggle(&mut self.pinned, name);
    }

    /// Whether the person is asked before it starts.
    pub(crate) fn asks(&self, name: &str) -> bool {
        self.asks.iter().any(|other| other == name)
    }

    pub(crate) fn ask(&mut self, name: &str) {
        toggle(&mut self.asks, name);
    }
}

/// How long the runs that passed usually take: the one in the middle.
pub(crate) fn usual(runs: &[Past]) -> Option<Duration> {
    let passed = runs.iter().filter(|past| past.outcome == Outcome::Passed);
    let mut times: Vec<_> = passed.map(Past::took).collect();
    times.sort_unstable();
    times.get(times.len() / 2).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_runs_stay() {
        let mut memory = Memory::default();
        for at in 0..12 {
            let took = Duration::from_secs(at);
            let at = i64::try_from(at).unwrap();
            memory.add("make:build".into(), at, took, State::Passed);
        }
        let runs = memory.of("make:build");
        assert_eq!(runs.len(), MOST_RUNS);
        assert_eq!((runs[0].at, runs[7].at), (4, 11));
        for at in 0..MOST_NAMES {
            let at = i64::try_from(at).unwrap();
            memory.add(format!("make:{at}"), 20 + at, Duration::ZERO, State::Failed);
        }
        assert_eq!(memory.runs.len(), MOST_NAMES);
        assert_eq!(memory.of("make:build"), []);
    }

    #[test]
    fn one_that_goes_is_not_kept_and_the_usual_time_is_of_those_that_passed() {
        let mut memory = Memory::default();
        for (seconds, state) in [
            (3, State::Passed),
            (90, State::Failed),
            (1, State::Passed),
            (80, State::Passed),
            (5, State::Running),
        ] {
            memory.add("x".into(), 0, Duration::from_secs(seconds), state);
        }
        assert_eq!(memory.of("x").len(), 4);
        assert_eq!(usual(memory.of("x")), Some(Duration::from_secs(3)));
        assert_eq!(usual(&[]), None);
    }

    #[test]
    fn pins_keep_their_order_and_survive_the_file() {
        let mut memory = Memory::default();
        for name in ["b", "a", "c", "a"] {
            memory.pin(name);
        }
        memory.ask("b");
        let text = serde_json::to_string(&memory).unwrap();
        let read: Memory = serde_json::from_str(&text).unwrap();
        assert_eq!(read, memory);
        assert_eq!(
            (read.pinned("b"), read.pinned("c"), read.pinned("a")),
            (Some(0), Some(1), None)
        );
        assert!(read.asks("b") && !read.asks("c"));
    }
}
