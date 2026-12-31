//! The runs of the project, each in a tab with its own output.

use super::{Console, State};
use crate::agent::FixLoop;
use crate::run_targets::Target;
use crate::runs::{Chosen, successor};
use crate::testing::{Pick, RunTests};
use crate::workspace::{Job, JobResult, RunConfig};
use std::collections::BTreeMap;

/// Tabs with ended runs that are kept. More of them close, the oldest first.
const MOST_ENDED: usize = 20;

/// One start of a program. The next start in the same tab has another one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct RunId(u64);

#[cfg(test)]
impl RunId {
    pub(crate) fn numbered(number: u64) -> Self {
        Self(number)
    }
}

/// What runs, whatever its place in the list of configurations is now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Key {
    Config(Chosen),
    /// A file of the project, by its path.
    Script(String),
    /// A target of the Makefile.
    Make(String),
}

impl Key {
    /// Whether both are the same thing in this list of configurations.
    pub(crate) fn is(&self, other: &Self, list: &[RunConfig]) -> bool {
        let (Self::Config(one), Self::Config(two)) = (self, other) else {
            return self == other;
        };
        match (one.position(list), two.position(list)) {
            (Some(one), Some(two)) => one == two,
            (None, None) => one.is(two),
            _ => false,
        }
    }

    /// The same configuration after the person's list was saved.
    pub(crate) fn follow(&mut self, old: &[RunConfig], new: &[RunConfig]) {
        if let Self::Config(chosen) = self
            && let Some(at) = chosen.position(old)
            && let Some(config) = successor(old, new, at)
        {
            *chosen = Chosen::of(config);
        }
    }
}

/// What a run was started with.
#[derive(Clone)]
pub(crate) struct Started {
    pub key: Key,
    pub config: RunConfig,
    /// The variables of the environment.
    pub variables: BTreeMap<String, String>,
    pub targets: Vec<Target>,
}

/// A run to start.
pub(crate) struct Start {
    pub key: Key,
    pub config: RunConfig,
    /// The variables and the targets of a run whose configuration is gone. Others get those that
    /// the project has now.
    pub kept: Option<(BTreeMap<String, String>, Vec<Target>)>,
    /// Only these of its tests; all without any.
    pub picks: Vec<Pick>,
    /// The run whose tab asks for it. If it still goes, it makes room for this one.
    pub tab: Option<RunId>,
    /// The fix loop that begins with this run.
    pub fix: Option<FixLoop>,
}

/// A run that starts once others have ended.
pub(crate) struct Restart {
    pub start: Start,
    waits: Vec<RunId>,
    /// One of them may still run.
    pub refused: bool,
}

pub(crate) struct Tab {
    pub id: RunId,
    pub what: Started,
    /// Tells runs with the same name apart.
    number: usize,
    pub console: Console,
    /// The results, when the configuration runs tests.
    pub tests: Option<RunTests>,
}

impl Tab {
    pub(crate) fn title(&self) -> String {
        let name = &self.what.config.name;
        if self.number == 1 {
            name.clone()
        } else {
            format!("{name} ({})", self.number)
        }
    }
}

#[derive(Default)]
pub(crate) struct Runs {
    tabs: Vec<Tab>,
    shown: Option<RunId>,
    last: u64,
    restarts: Vec<Restart>,
    /// The person is asked whether to restart what runs.
    pub asking: Option<Start>,
    /// The person is asked whether to start what asks each time.
    pub confirming: Option<Start>,
}

impl Runs {
    pub(crate) fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub(crate) fn tab(&self, id: RunId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub(crate) fn tab_mut(&mut self, id: RunId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// Takes the results that came since the last frame. Returns whether more wait.
    pub(crate) fn poll_tests(&mut self, most: std::time::Duration) -> bool {
        let mut going: Vec<_> = self
            .tabs
            .iter_mut()
            .filter_map(|tab| tab.tests.as_mut())
            .filter(|tests| tests.is_active())
            .collect();
        let share = most / u32::try_from(going.len().max(1)).unwrap_or(1);
        let mut waits = false;
        for tests in &mut going {
            waits |= tests.poll(share);
        }
        waits
    }

    /// The tab whose output is on screen.
    pub(crate) fn shown(&self) -> Option<&Tab> {
        self.tab(self.shown?)
    }

    pub(crate) fn shown_mut(&mut self) -> Option<&mut Tab> {
        self.tab_mut(self.shown?)
    }

    pub(crate) fn show(&mut self, id: RunId) {
        self.shown = Some(id);
    }

    pub(super) fn consoles(&mut self) -> impl Iterator<Item = (RunId, &mut Console)> {
        self.tabs.iter_mut().map(|tab| (tab.id, &mut tab.console))
    }

    /// The runs that have not ended.
    pub(crate) fn going(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().filter(|tab| tab.console.is_active())
    }

    /// Those of them that run this.
    pub(crate) fn going_of(&self, key: &Key, list: &[RunConfig]) -> Vec<RunId> {
        let same = self.going().filter(|tab| tab.what.key.is(key, list));
        same.map(|tab| tab.id).collect()
    }

    /// The run of this that goes, or the last one that ended.
    pub(crate) fn latest(&self, key: &Key, list: &[RunConfig]) -> Option<&Tab> {
        let same = self.tabs.iter().filter(|tab| tab.what.key.is(key, list));
        same.max_by_key(|tab| (tab.console.is_active(), tab.id.0))
    }

    /// The run of this whose name has no number, or the lowest one.
    pub(crate) fn first(&self, key: &Key, list: &[RunConfig]) -> Option<&Tab> {
        let same = self.tabs.iter().filter(|tab| tab.what.key.is(key, list));
        same.min_by_key(|tab| tab.number)
    }

    /// The runs that have to end before this one may start.
    pub(crate) fn in_the_way(&self, start: &Start, list: &[RunConfig]) -> Vec<RunId> {
        let own = start.tab.and_then(|id| self.tab(id));
        if let Some(own) = own.filter(|tab| tab.console.is_active()) {
            return vec![own.id];
        }
        if start.config.allow_several {
            return Vec::new();
        }
        self.going_of(&start.key, list)
    }

    /// Whether a restart of it waits already.
    pub(crate) fn restarts(&self, key: &Key, list: &[RunConfig]) -> bool {
        let mut waiting = self.restarts.iter();
        waiting.any(|restart| restart.start.key.is(key, list))
    }

    /// The fix loop that begins once a question is answered or another run has ended.
    pub(crate) fn coming_fix(&self) -> Option<&FixLoop> {
        let waiting = self.restarts.iter().map(|restart| &restart.start);
        let mut starts = waiting.chain(&self.asking);
        starts.find_map(|start| start.fix.as_ref())
    }

    pub(crate) fn waits_to_restart(&self, id: RunId) -> bool {
        let mut waiting = self.restarts.iter();
        waiting.any(|restart| restart.waits.contains(&id))
    }

    /// Whether all these runs are being ended.
    pub(crate) fn are_stopping(&self, ids: &[RunId]) -> bool {
        let mut tabs = ids.iter().filter_map(|id| self.tab(*id));
        tabs.all(|tab| tab.console.state() == State::Stopping)
    }

    /// The person stops a run. What waits for it to start again no longer does.
    pub(crate) fn stop_for_good(&mut self, id: RunId) {
        self.restarts.retain(|restart| !restart.waits.contains(&id));
        self.stop(id);
    }

    fn stop(&mut self, id: RunId) {
        if let Some(tab) = self.tab_mut(id) {
            tab.console.stop();
        }
    }

    /// Ends the runs in the way, and starts this one after them.
    pub(crate) fn restart(&mut self, start: Start, waits: Vec<RunId>) {
        for id in &waits {
            self.stop(*id);
        }
        self.restarts.push(Restart {
            start,
            waits,
            refused: false,
        });
    }

    /// A run ended. Returns the restarts that waited for it alone.
    pub(crate) fn ended(&mut self, id: RunId, result: &JobResult) -> Vec<Restart> {
        // After the others nothing of the run is left, or it never was there.
        let refused = matches!(
            result,
            JobResult::MayRun | JobResult::TargetFailed(_) | JobResult::NoResult
        );
        for restart in &mut self.restarts {
            if restart.waits.contains(&id) {
                restart.waits.retain(|other| *other != id);
                restart.refused |= refused;
            }
        }
        let ready = self
            .restarts
            .extract_if(.., |restart| restart.waits.is_empty());
        ready.collect()
    }

    /// Opens a tab for a program that was just started, or takes the one of an ended run of the
    /// same thing: `tab` before others, and never `held`. The new tab has the results of the old
    /// one until it gets its own. Returns the runs whose output is gone.
    pub(crate) fn open(
        &mut self,
        what: Started,
        console: Console,
        (tab, held): (Option<RunId>, Option<RunId>),
        list: &[RunConfig],
    ) -> (RunId, Vec<Tab>) {
        self.last += 1;
        let id = RunId(self.last);
        let free = |other: &Tab| {
            let wanted = tab == Some(other.id);
            let same = Some(other.id) != held && other.what.key.is(&what.key, list);
            !other.console.is_active() && (wanted || same)
        };
        let own = self.tabs.iter().position(|other| tab == Some(other.id));
        let own = own.filter(|at| free(&self.tabs[*at]));
        let at = own.or_else(|| self.tabs.iter().position(free));
        let mut gone = Vec::new();
        let mut number = None;
        let mut tests = None;
        let place = at.unwrap_or(self.tabs.len());
        if at.is_some() {
            let mut old = self.tabs.remove(place);
            tests = old.tests.take();
            number = (old.what.config.name == what.config.name).then_some(old.number);
            if self.shown == Some(old.id) {
                self.shown = Some(id);
            }
            gone.push(old);
        }
        let number = number.unwrap_or_else(|| self.free_number(&what.config.name));
        let tab = Tab {
            id,
            what,
            number,
            console,
            tests,
        };
        self.tabs.insert(place, tab);
        if self.shown().is_none() {
            self.shown = Some(id);
        }
        while self
            .tabs
            .iter()
            .filter(|tab| !tab.console.is_active())
            .count()
            > MOST_ENDED
        {
            let old = self.tabs.iter().filter(|tab| {
                let kept = [held, self.shown].contains(&Some(tab.id));
                !kept && !tab.console.is_active()
            });
            let Some(old) = old.map(|tab| tab.id).min_by_key(|id| id.0) else {
                break;
            };
            gone.extend(self.close(old));
        }
        (id, gone)
    }

    /// The first number that no other run with this name has.
    fn free_number(&self, name: &str) -> usize {
        let same = self.tabs.iter().filter(|tab| tab.what.config.name == name);
        let taken: Vec<_> = same.map(|tab| tab.number).collect();
        let mut numbers = 1..=taken.len() + 1;
        numbers.find(|n| !taken.contains(n)).unwrap_or(1)
    }

    /// Closes the tab of an ended run, and shows the one beside it.
    pub(crate) fn close(&mut self, id: RunId) -> Option<Tab> {
        let at = self.tabs.iter().position(|tab| tab.id == id)?;
        if self.tabs[at].console.is_active() {
            return None;
        }
        let tab = self.tabs.remove(at);
        if self.shown == Some(id) {
            let next = self.tabs.get(at).or(self.tabs.last());
            self.shown = next.map(|tab| tab.id);
        }
        Some(tab)
    }

    /// Goes on with configurations that the person renamed.
    pub(crate) fn follow(&mut self, old: &[RunConfig], new: &[RunConfig]) {
        for at in 0..self.tabs.len() {
            let what = &mut self.tabs[at].what;
            what.key.follow(old, new);
            let Key::Config(Chosen { name, .. }) = &what.key else {
                continue;
            };
            let name = name.clone();
            if what.config.name != name {
                // Counted without its old name.
                what.config.name.clear();
                let number = self.free_number(&name);
                self.tabs[at].number = number;
                self.tabs[at].what.config.name = name;
            }
        }
        let waiting = self.restarts.iter_mut().map(|restart| &mut restart.start);
        for start in waiting.chain(&mut self.asking).chain(&mut self.confirming) {
            start.key.follow(old, new);
        }
    }

    /// Hands over every run that has not ended, and forgets what would start.
    pub(super) fn leave(&mut self) -> Vec<(String, Job)> {
        self.restarts.clear();
        self.asking = None;
        self.confirming = None;
        let mut left = Vec::new();
        for tab in &mut self.tabs {
            if let Some(job) = tab.console.leave() {
                left.push((tab.title(), job));
            }
        }
        left
    }

    /// Whether a run is in this state now.
    #[cfg(test)]
    pub(crate) fn is(&self, id: RunId, state: State) -> bool {
        self.tab(id).is_some_and(|tab| tab.console.state() == state)
    }
}

#[cfg(test)]
mod tests;
