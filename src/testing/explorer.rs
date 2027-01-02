//! What the explorer knows: the lists of tests with their results, and what is being run.

use super::runner::{Pick, Runner, Spot};
use super::session::Session;
use super::{Case, Found, Scope, Set, Source, Status};
use crate::output_links::Links;
use crate::{App, Path, PathBuf};
use neruvik_editor::gutter::{ColorRole, Icon, Mark, Place as Edge};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// What tells one group of tests from the others.
fn key(case: &Case) -> (Option<String>, String) {
    (case.suite().map(str::to_owned), case.group().to_owned())
}

/// Whether a file that a runner told, perhaps in a target, is this file of the project.
fn is_file_of(told: &str, path: &Path) -> bool {
    let told = Path::new(told);
    let mut told = told.components().rev().map(std::path::Component::as_os_str);
    path.components()
        .rev()
        .all(|part| told.next() == Some(part.as_os_str()))
}

/// How well a file fits what is known of a test whose runner told no file. More is better.
pub(super) fn near(runner: Runner, case: &Case, path: &Path) -> u32 {
    /// Whether a path has these parts at its end.
    fn ends_with(path: &str, end: &str) -> bool {
        !end.is_empty()
            && path
                .strip_suffix(end)
                .is_some_and(|start| start.is_empty() || start.ends_with('/'))
    }
    let text = path.to_string_lossy().replace('\\', "/");
    let (directory, file) = text.rsplit_once('/').unwrap_or(("", &text));
    let parent = directory.rsplit('/').next().unwrap_or_default();
    let module = match file.split_once('.').map_or(file, |(stem, _)| stem) {
        "mod" | "__init__" => parent,
        stem => stem,
    };
    let mut score = 0;
    let mut modules = case.group().split([':', '/', '\\', '.']);
    if modules.any(|part| !part.is_empty() && part == module) {
        score += 8;
    }
    let place = runner.kit().place(case).unwrap_or_default();
    if ends_with(&text, place) || ends_with(place, directory) {
        score += 4;
    }
    // Of packages with the same modules, the one with the name of the directory.
    let suite = case.suite().unwrap_or_default();
    let named = |part: &str| suite.contains(&format!("({})", part.replace('-', "_")));
    if directory.split('/').any(named) {
        score += 1;
    }
    score
}

/// Files whose tests are remembered for the gutter.
const MOST_FILES: usize = 8;

/// Where tests run.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Place {
    /// On this computer.
    Local,
    /// In the run target with this ID.
    Target(String),
}

/// What the person chose for a project. It is kept with the session.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Choice {
    pub runner: Option<String>,
    pub place: Option<Place>,
}

/// The tests of one runner.
#[derive(Default)]
pub(crate) struct List {
    pub cases: Vec<Case>,
    index: HashMap<String, usize>,
    pub error: Option<String>,
    /// What the last list does not have, such as tests that need an environment.
    pub note: Option<String>,
    /// What the runner wrote besides its report.
    pub said: String,
    /// It was asked for.
    pub loaded: bool,
    pub(super) version: Option<(u32, u32)>,
    /// The command of the last run in a target.
    pub(super) command: String,
    pub(crate) links: Option<Linked>,
    /// Grows with every change, for what is drawn from it.
    pub changes: u64,
    /// How many tests the program said that it will run.
    pub count: Option<usize>,
    /// All tests that will run were known when the run began.
    planned: bool,
    /// How many tests and data sets got a result in the last run.
    done: usize,
    /// How many tests of the last run have no result.
    pub missing: usize,
    /// The person stopped the last run.
    pub stopped: bool,
    /// The code with which the program of a run configuration ended.
    pub code: Option<i32>,
    /// How long whole suites took, for runners that tell only this.
    pub times: HashMap<String, Duration>,
    began: Option<Instant>,
    /// How long the last run took.
    took: Option<Duration>,
}

/// Whether a test has ended with this.
fn is_settled(status: Status) -> bool {
    !matches!(status, Status::Running | Status::Unknown)
}

/// What leads from the output to the files, for one place and the settings of its target.
pub(crate) struct Linked {
    pub(super) about: String,
    pub(crate) links: Links,
}

impl List {
    #[cfg(test)]
    pub(crate) fn new(cases: Vec<Case>) -> Self {
        let mut list = Self {
            cases,
            ..Self::default()
        };
        list.number();
        list
    }

    fn number(&mut self) {
        let ids = self.cases.iter().enumerate();
        self.index = ids.map(|(index, case)| (case.id.clone(), index)).collect();
        self.changes += 1;
    }

    pub(crate) fn case(&self, id: &str) -> Option<&Case> {
        self.index.get(id).map(|index| &self.cases[*index])
    }

    pub(crate) fn links(&mut self) -> Option<&mut Links> {
        self.links.as_mut().map(|linked| &mut linked.links)
    }

    /// A run begins.
    pub(super) fn begin(&mut self) {
        self.count = None;
        self.planned = false;
        self.done = 0;
        self.missing = 0;
        self.stopped = false;
        self.began = Some(Instant::now());
        self.took = None;
        self.changes += 1;
    }

    /// How long the last run took, or takes until now.
    pub(crate) fn time(&self) -> Option<Duration> {
        self.took.or_else(|| Some(self.began?.elapsed()))
    }

    /// How many tests of the last run have ended, and of how many, if that is known.
    pub(crate) fn progress(&self) -> (usize, Option<usize>) {
        let running = |case: &Case| {
            if case.sets.is_empty() {
                usize::from(case.status == Status::Running)
            } else {
                let sets = case.sets.iter();
                sets.filter(|set| set.status == Status::Running).count()
            }
        };
        let left = || self.done + self.cases.iter().map(running).sum::<usize>();
        // A program that says it for one part after another knows less than the plan at first.
        let all = self.count.max(self.planned.then(left));
        (self.done, all.map(|all| all.max(self.done)))
    }

    /// Whether any test has a result.
    pub(crate) fn has_results(&self) -> bool {
        self.cases.iter().any(|case| is_settled(case.status))
    }

    /// Takes a new list. Tests that are still there keep their results. A list `without_sets`
    /// says nothing about data sets.
    pub(super) fn relist(&mut self, found: Vec<Found>, without_sets: bool) {
        let mut before: HashMap<String, Case> = std::mem::take(&mut self.cases)
            .into_iter()
            .map(|case| (case.id.clone(), case))
            .collect();
        self.index.clear();
        for Found {
            id,
            set,
            file,
            title,
            ..
        } in found
        {
            let index = self.place(&id);
            let case = &mut self.cases[index];
            case.title = title;
            let known = before.get_mut(&id);
            if case.file.is_none() {
                case.file = file;
            }
            if let Some(label) = set {
                let old = known.and_then(|known| {
                    let at = known.sets.iter().position(|set| set.label == label)?;
                    Some(known.sets.swap_remove(at))
                });
                case.sets.push(old.unwrap_or(Set {
                    label,
                    status: Status::Unknown,
                    output: String::new(),
                    time: None,
                }));
                case.status = Status::of_sets(&case.sets);
            } else if let Some(known) = known {
                if without_sets {
                    case.sets = std::mem::take(&mut known.sets);
                }
                case.status = known.status;
                case.time = known.time;
                case.output = std::mem::take(&mut known.output);
            }
        }
        // Tests of one suite, and of one class in it, stay together in the order of the runner.
        let mut suites = HashMap::new();
        let mut groups = HashMap::new();
        for case in &self.cases {
            let next = suites.len();
            suites
                .entry(case.suite().map(str::to_owned))
                .or_insert(next);
            let next = groups.len();
            groups.entry(key(case)).or_insert(next);
        }
        self.cases.sort_by_cached_key(|case| {
            let suite = suites.get(&case.suite().map(str::to_owned)).copied();
            (suite, groups.get(&key(case)).copied())
        });
        self.number();
    }

    /// The case with this ID, made when it is new.
    fn place(&mut self, id: &str) -> usize {
        if let Some(index) = self.index.get(id) {
            return *index;
        }
        let index = self.cases.len();
        self.index.insert(id.to_owned(), index);
        self.cases.push(Case {
            id: id.to_owned(),
            ..Case::default()
        });
        index
    }

    /// Marks the tests that will run.
    pub(super) fn start(&mut self, picks: &[Pick]) {
        self.begin();
        self.planned = !self.cases.is_empty();
        if picks.is_empty() {
            for case in &mut self.cases {
                case.start(None);
            }
        }
        for pick in picks {
            if pick.suite {
                let of_suite = |case: &&mut Case| case.suite() == Some(&pick.id);
                self.cases
                    .iter_mut()
                    .filter(of_suite)
                    .for_each(|case| case.start(None));
                continue;
            }
            let index = self.place(&pick.id);
            self.cases[index].start(pick.set.as_deref());
        }
    }

    pub(super) fn take(&mut self, found: Vec<Found>) {
        self.changes += 1;
        for found in found {
            match found.scope {
                Scope::Group => {
                    self.take_group(&found);
                    continue;
                }
                Scope::Suite => {
                    self.times.extend(found.time.map(|time| (found.id, time)));
                    continue;
                }
                Scope::Test => {}
            }
            let index = self.place(&found.id);
            let case = &mut self.cases[index];
            case.file = found.file.or_else(|| case.file.take());
            case.title = found.title.or_else(|| case.title.take());
            let Some(label) = found.set else {
                if found.status == Status::Running {
                    case.status = Status::Running;
                    continue;
                }
                // Data sets that this run did not have are gone.
                case.sets.retain(|set| is_settled(set.status));
                if case.sets.is_empty() && !is_settled(case.status) {
                    self.done += 1;
                }
                let failed = case.sets.iter().any(|set| set.status.is_failure());
                case.status = if failed && !found.status.is_failure() {
                    Status::Failed
                } else {
                    found.status
                };
                case.output = found.output;
                case.time = found.time;
                continue;
            };
            let at = case.sets.iter().position(|set| set.label == label);
            let at = at.unwrap_or_else(|| {
                case.sets.push(Set {
                    label,
                    status: Status::Unknown,
                    output: String::new(),
                    time: None,
                });
                case.sets.len() - 1
            });
            let set = &mut case.sets[at];
            if is_settled(found.status) && !is_settled(set.status) {
                self.done += 1;
            }
            set.status = found.status;
            set.output = found.output;
            set.time = found.time;
            case.output.clear();
            case.time = case.sets.iter().map(|set| set.time).sum();
            case.status = Status::of_sets(&case.sets);
        }
    }

    /// Nothing of a group ran because it could not be prepared.
    fn take_group(&mut self, found: &Found) {
        let running = |case: &&mut Case| case.group() == found.id && case.status == Status::Running;
        for case in self.cases.iter_mut().filter(running) {
            case.status = found.status;
            case.output.clone_from(&found.output);
            for set in &mut case.sets {
                set.status = Status::Unknown;
            }
        }
    }

    /// Ends what still seems to run. Data sets that a whole run did not have are gone. Gives how
    /// many tests have no result.
    pub(super) fn finish(&mut self, whole: bool) -> usize {
        self.changes += 1;
        self.took = self.took.or_else(|| Some(self.began?.elapsed()));
        let mut missing = 0;
        for case in &mut self.cases {
            let had_sets = !case.sets.is_empty();
            if whole && case.sets.iter().any(|set| set.status != Status::Running) {
                case.sets.retain(|set| set.status != Status::Running);
            }
            for set in &mut case.sets {
                if set.status == Status::Running {
                    set.status = Status::Unknown;
                }
            }
            if case.status != Status::Running {
                continue;
            }
            case.status = if had_sets {
                Status::of_sets(&case.sets)
            } else {
                Status::Unknown
            };
            if case.status == Status::Unknown {
                missing += 1;
            }
        }
        self.missing = missing;
        missing
    }

    /// The case for a test in the text of a file.
    pub(super) fn case_for(&self, runner: Runner, path: &Path, spot: &Spot) -> Option<&Case> {
        if let Some(id) = &spot.id {
            return self.case(id);
        }
        // A runner that told files is asked about them: names repeat among its files.
        if self.cases.iter().any(|case| case.file.is_some()) {
            return self.cases.iter().find(|case| {
                let file = case.file.as_deref();
                case.name() == spot.name && file.is_some_and(|file| is_file_of(file, path))
            });
        }
        let matching = self.cases.iter().filter(|case| case.name() == spot.name);
        // Of several that are as good, the one with the shortest suite: the package at the top.
        matching.rev().max_by_key(|case| {
            let suite = case.suite().map_or(0, str::len);
            (near(runner, case, path), Reverse(suite))
        })
    }

    /// The failed tests, and of those with data sets only the failed sets.
    pub(crate) fn failed(&self) -> Vec<Pick> {
        let failed = self.cases.iter().filter(|case| case.status.is_failure());
        failed
            .flat_map(|case| {
                let pick = |set: Option<&Set>| Pick {
                    id: case.id.clone(),
                    set: set.map(|set| set.label.clone()),
                    file: case.file.clone(),
                    suite: false,
                };
                let sets = case.sets.iter().filter(|set| set.status.is_failure());
                let sets: Vec<_> = sets.map(|set| pick(Some(set))).collect();
                if sets.is_empty() {
                    vec![pick(None)]
                } else {
                    sets
                }
            })
            .collect()
    }

    /// How many tests passed, failed and were skipped. A test with data sets counts as these.
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        let count = |is: fn(Status) -> bool| {
            let of = |case: &Case| {
                if case.sets.is_empty() {
                    return usize::from(is(case.status));
                }
                let sets = case.sets.iter().filter(|set| is(set.status)).count();
                // A test can fail besides its subtests.
                sets.max(usize::from(is(Status::Failed) && is(case.status)))
            };
            self.cases.iter().map(of).sum()
        };
        (
            count(Status::is_pass),
            count(Status::is_failure),
            count(Status::is_skip),
        )
    }
}

impl Case {
    fn start(&mut self, only: Option<&str>) {
        self.output.clear();
        self.time = None;
        self.status = Status::Running;
        for set in &mut self.sets {
            if only.is_none_or(|only| only == set.label) {
                set.status = Status::Running;
                set.output.clear();
                set.time = None;
            }
        }
    }
}

/// A test whose mark in the gutter was clicked.
#[derive(Clone)]
pub(super) struct Wanted {
    pub(super) path: PathBuf,
    pub(super) spot: Spot,
    /// Its text, which can say whose test it is.
    pub(super) text: String,
}

/// What is being listed or run. It keeps its runner when the person chooses another one.
pub(super) struct Active {
    pub(super) runner: Runner,
    pub(super) session: Session,
    /// The tests of a run; none for a list.
    pub(super) picks: Option<Vec<Pick>>,
    pub(super) stopping: bool,
}

/// Looks which runners the project has.
pub(super) struct Finding {
    pub(super) found: Receiver<Vec<Runner>>,
    /// The person asked for the list, so it may start what a target needs.
    pub(super) asked: bool,
}

/// The tests in the text of a file, for the gutter, which is drawn all the time.
struct Marked {
    runner: Runner,
    path: PathBuf,
    text: String,
    spots: Arc<[Spot]>,
    /// The text alone says that Codeception runs it.
    own: bool,
}

/// The explorer's state.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the panel, each remembered between frames"
)]
pub struct Explorer {
    /// What the project has. Empty until it was looked at.
    pub(crate) runners: Vec<Runner>,
    /// The one that is shown.
    pub(crate) runner: Option<Runner>,
    pub(crate) choice: Choice,
    pub(crate) lists: BTreeMap<Runner, List>,
    pub(crate) view: crate::ui::ResultsView,
    /// What the runner wrote is shown.
    pub(crate) said: bool,
    /// Why no tests can be shown at all.
    pub(crate) error: Option<String>,
    /// The project was looked at.
    pub(crate) loaded: bool,
    /// The person opened the panel in this project. Listing tests runs code of the project, so a
    /// panel that was open before the project was does not do it by itself.
    pub(super) entered: bool,
    /// The person opened the panel after the project was looked at.
    pub(super) due: bool,
    pub(super) finding: Option<Finding>,
    pub(super) active: Option<Active>,
    /// To run once their runner has a list, which also tells its version.
    pub(super) after: Option<Vec<Pick>>,
    /// The same for a test in a file.
    pub(super) wanted: Option<Wanted>,
    /// To open once it is known which file of the project it is in.
    pub(super) opening: Option<(Source, String)>,
    pub(super) opened: Option<Receiver<Option<(PathBuf, usize)>>>,
    marked: RefCell<VecDeque<Marked>>,
}

impl Explorer {
    pub(crate) fn new(choice: Choice) -> Self {
        Self {
            choice,
            ..Self::default()
        }
    }

    pub fn busy(&self) -> bool {
        self.active.is_some() || self.finding.is_some()
    }

    /// The person opens the panel.
    pub(crate) fn enter(&mut self) {
        self.entered = true;
        self.due = self.loaded;
    }

    /// Whether the panel may list tests on this computer without being asked to.
    pub(crate) fn entered(&self) -> bool {
        self.entered
    }

    /// The tests are being ended.
    pub(crate) fn stopping(&self) -> bool {
        self.active.as_ref().is_some_and(|active| active.stopping)
    }

    /// The runner whose tests are being listed or run.
    pub(crate) fn running(&self) -> Option<Runner> {
        self.active.as_ref().map(|active| active.runner)
    }

    pub(crate) fn list(&self) -> Option<&List> {
        self.lists.get(&self.runner?)
    }

    /// The runner for a file. When `PHPUnit` and Codeception both can have it, the file says
    /// whose it is, and otherwise the list that has its tests; else the one that is shown.
    pub(super) fn runner_of(&self, path: &Path, text: &str) -> Option<Runner> {
        let fits: Vec<_> = Runner::of_file(path)
            .filter(|runner| self.runners.is_empty() || self.runners.contains(runner))
            .collect();
        let shown = self.runner.filter(|runner| fits.contains(runner));
        if fits.contains(&Runner::Phpunit) && fits.contains(&Runner::Codeception) {
            if self.marked(Runner::Codeception, path, text).1 {
                return Some(Runner::Codeception);
            }
            let has = |runner: &Runner| {
                let list = self.lists.get(runner);
                let spots = self.spots(*runner, path, text);
                list.is_some_and(|list| {
                    spots
                        .iter()
                        .any(|spot| list.case_for(*runner, path, spot).is_some())
                })
            };
            let both = [shown, Some(Runner::Codeception), Some(Runner::Phpunit)];
            if let Some(runner) = both.into_iter().flatten().find(|runner| has(runner)) {
                return Some(runner);
            }
        }
        shown.or_else(|| fits.first().copied())
    }

    /// The tests in the text of a file.
    pub(super) fn spots(&self, runner: Runner, path: &Path, text: &str) -> Arc<[Spot]> {
        self.marked(runner, path, text).0
    }

    /// What is known about a file, read again only when its text changes.
    fn marked(&self, runner: Runner, path: &Path, text: &str) -> (Arc<[Spot]>, bool) {
        let mut marked = self.marked.borrow_mut();
        let known = marked
            .iter()
            .position(|known| known.runner == runner && known.path == path && known.text == text);
        if let Some(known) = known {
            return (Arc::clone(&marked[known].spots), marked[known].own);
        }
        marked.retain(|known| known.path != path || known.runner != runner);
        marked.truncate(MOST_FILES - 1);
        let spots: Arc<[Spot]> = runner.kit().spots(path, text).into();
        let own = runner == Runner::Codeception && super::codeception::owns_text(path, text);
        marked.push_front(Marked {
            runner,
            path: path.to_path_buf(),
            text: text.to_owned(),
            spots: Arc::clone(&spots),
            own,
        });
        (spots, own)
    }

    /// The runner whose tests run; none while they are only listed.
    pub(crate) fn running_tests(&self) -> Option<Runner> {
        let active = self.active.as_ref()?;
        active.picks.as_ref().map(|_| active.runner)
    }

    /// Asks the tests to end, and hands them over with their name.
    pub(crate) fn leave(&mut self) -> Option<(String, crate::leaving::Ended)> {
        let active = self.active.take()?;
        let name = t!("leaving.tests", name = active.runner.name()).into_owned();
        Some((name, active.session.leave()))
    }

    pub(super) fn list_mut(&mut self, runner: Runner) -> &mut List {
        self.lists.entry(runner).or_default()
    }
}

/// The play, pass and fail marks of a file's test functions.
pub fn gutter_marks(app: &App, tab: &crate::Document) -> Vec<Mark> {
    let Some(runner) = app.tests.runner_of(&tab.relative, &tab.text) else {
        return Vec::new();
    };
    let list = app.tests.lists.get(&runner);
    let version = list.and_then(|list| list.version);
    let spots = app.tests.spots(runner, &tab.relative, &tab.text);
    spots
        .iter()
        .filter(|spot| match (spot.before, version) {
            (Some(before), Some((major, _))) => major < before,
            _ => true,
        })
        .map(|spot| {
            let case = list.and_then(|list| list.case_for(runner, &tab.relative, spot));
            let status = case.map_or_default(|case| case.status);
            let (glyph, role) = match status {
                Status::Passed => ("✓", ColorRole::Success),
                Status::Warned | Status::Risky => ("✓", ColorRole::Warning),
                Status::Failed | Status::Errored => ("✗", ColorRole::Error),
                Status::Running => ("◌", ColorRole::Accent),
                Status::Skipped | Status::Incomplete | Status::Unknown => ("▶", ColorRole::Muted),
            };
            Mark {
                line: spot.line,
                icon: Icon::Glyph(glyph),
                role,
                place: Edge::Edge,
                tooltip: Some(format!(
                    "{}: {}",
                    t!("tests_panel.run_one", name = spot.name),
                    status.name()
                )),
                action: Some(crate::gutter::RUN_TEST),
            }
        })
        .collect()
}

#[cfg(test)]
impl Explorer {
    /// An explorer that shows these tests of a runner.
    pub(crate) fn with(runner: Runner, cases: Vec<Case>) -> Self {
        Self {
            runners: vec![runner],
            runner: Some(runner),
            lists: BTreeMap::from([(runner, List::new(cases))]),
            loaded: true,
            ..Self::default()
        }
    }

    /// Uses the paths of a target for the shown list, without running anything.
    pub(crate) fn show_paths(
        &mut self,
        launcher: &crate::run_targets::Launcher,
        target: &str,
        ctx: &crate::Context,
    ) {
        let start = neruvik_plugin_api::targets::Directory::Project(".".into());
        let linked = Linked {
            about: String::new(),
            links: Links::there(launcher, target, start, ctx),
        };
        if let Some(runner) = self.runner {
            self.list_mut(runner).links = Some(linked);
        }
    }

    /// The status of a test function in a file, by its name.
    pub(crate) fn status_of(&self, path: &Path, name: &str) -> Option<Status> {
        let spot = Spot {
            line: 0,
            name: name.to_owned(),
            id: None,
            before: None,
        };
        let runner = self.runner_of(path, "")?;
        let list = self.lists.get(&runner)?;
        list.case_for(runner, path, &spot).map(|case| case.status)
    }

    pub(crate) fn ids(&self) -> Vec<String> {
        let cases = self.list().into_iter().flat_map(|list| &list.cases);
        cases.map(|case| case.id.clone()).collect()
    }
}
