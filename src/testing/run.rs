//! The tests of one run configuration that was started: their results, which belong to this run
//! alone, and what the person looks at.

use super::explorer::List;
use super::runner::{Pick, Runner};
use super::session::Update;
use crate::workspace::JobResult;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// What the tab of the run shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Tests,
    Console,
}

pub(crate) struct RunTests {
    pub runner: Runner,
    pub list: List,
    pub view: crate::ui::ResultsView,
    /// The page that the person chose.
    page: Option<Page>,
    /// None once the run has ended.
    updates: Option<Receiver<Update>>,
}

impl RunTests {
    pub(super) fn new(runner: Runner, updates: Receiver<Update>) -> Self {
        let mut list = List::default();
        list.begin();
        Self {
            runner,
            list,
            view: crate::ui::ResultsView::default(),
            page: None,
            updates: Some(updates),
        }
    }

    /// Goes on in the place of an earlier run in the same tab, as the person left it. When only
    /// some of its tests run again, the others keep their results.
    pub(crate) fn follow(&mut self, earlier: Self, picks: &[Pick]) {
        if earlier.runner != self.runner {
            return;
        }
        self.view = earlier.view;
        self.view.changed();
        self.page = earlier.page;
        if !picks.is_empty() {
            self.list = earlier.list;
            self.list.error = None;
            self.list.start(picks);
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.updates.is_some()
    }

    /// Without any result, such as when the project does not compile, the console has the reason.
    pub(crate) fn page(&self) -> Page {
        let nothing = !self.is_active() && !self.list.has_results();
        let page = if nothing { Page::Console } else { Page::Tests };
        self.page.unwrap_or(page)
    }

    pub(crate) fn show(&mut self, page: Page) {
        self.page = Some(page);
    }

    /// Takes what became known, for at most this long. Returns whether more waits.
    pub(crate) fn poll(&mut self, most: Duration) -> bool {
        let started = Instant::now();
        while let Some(updates) = &self.updates {
            match updates.try_recv() {
                Ok(Update::Found(found)) => self.list.take(found),
                Ok(Update::Count(count)) => self.list.count = Some(count),
                Ok(Update::Command(_) | Update::Started) => {}
                Ok(Update::Ended(result, ending)) => {
                    self.updates = None;
                    self.list.take(ending.found);
                    let missing = self.list.finish(ending.whole);
                    // Tests that never began have no names here, but the program counted them.
                    let (done, all) = self.list.progress();
                    let left = all.map_or(0, |all| all - done);
                    self.list.missing = missing.max(left);
                    self.list.stopped = result.was_stopped();
                    if let JobResult::Exited(status) = &result {
                        self.list.code = status.code();
                    }
                    self.list.error = ending.problem;
                    self.list.said = ending.said;
                    if !self.list.has_results() {
                        self.page = None;
                    }
                }
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => {
                    self.updates = None;
                    self.list.finish(false);
                }
            }
            if started.elapsed() > most {
                return true;
            }
        }
        false
    }
}
