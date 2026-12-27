//! The tree of the results: its groups with their states, and the rows that are shown of it.

use crate::output_links::Links;
use crate::testing::{Case, List, Runner, Status};
use std::collections::HashMap;
use std::time::Duration;

/// A test, or one of its data sets.
pub(crate) type Key = (String, Option<String>);

/// How tests are put into groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Grouping {
    /// By suite or namespace, and by class or module.
    #[default]
    Structure,
    Directory,
}

/// What became of tests and data sets. A test with data sets counts as these.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Counts {
    pub passed: usize,
    pub failed: usize,
    /// Those of the failed ones that ended with an error.
    pub errored: usize,
    pub skipped: usize,
    pub running: usize,
    pub unknown: usize,
}

impl Counts {
    fn count(&mut self, status: Status) {
        self.errored += usize::from(status == Status::Errored);
        *match status {
            _ if status.is_pass() => &mut self.passed,
            _ if status.is_failure() => &mut self.failed,
            _ if status.is_skip() => &mut self.skipped,
            Status::Running => &mut self.running,
            _ => &mut self.unknown,
        } += 1;
    }

    fn add(&mut self, other: Self) {
        self.passed += other.passed;
        self.failed += other.failed;
        self.errored += other.errored;
        self.skipped += other.skipped;
        self.running += other.running;
        self.unknown += other.unknown;
    }

    pub(super) fn all(self) -> usize {
        self.passed + self.failed + self.skipped + self.running + self.unknown
    }

    /// The state of a group with these tests.
    pub(super) fn status(self) -> Status {
        if self.running > 0 {
            Status::Running
        } else if self.failed > 0 {
            Status::Failed
        } else if self.unknown > 0 {
            Status::Unknown
        } else if self.passed > 0 {
            Status::Passed
        } else {
            Status::Skipped
        }
    }

    fn of(case: &Case) -> Self {
        let mut counts = Self::default();
        if case.sets.is_empty() {
            counts.count(case.status);
        } else {
            for set in &case.sets {
                counts.count(set.status);
            }
            // A test can fail besides its subtests.
            if case.status.is_failure() && counts.failed == 0 {
                counts.failed = 1;
            }
        }
        counts
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Child {
    Node(usize),
    Case(usize),
}

#[derive(Debug)]
pub(super) struct Node {
    /// Tells it from all others, also after the tree was built again.
    pub key: String,
    pub label: String,
    /// The suite of the runner that it stands for.
    pub suite: Option<String>,
    pub counts: Counts,
    /// How long its tests took, when this is known of all of them.
    pub time: Option<Duration>,
    children: Vec<Child>,
}

#[derive(Default)]
pub(super) struct Tree {
    pub nodes: Vec<Node>,
    roots: Vec<Child>,
    pub counts: Counts,
}

/// A group above a test.
struct Level {
    /// What tells it from others beside it.
    name: String,
    label: String,
    /// The name is that of a suite of the runner.
    suite: bool,
}

impl Level {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            label: name.to_owned(),
            suite: false,
        }
    }
}

/// Finds the groups of tests.
struct Levels<'l> {
    runner: Runner,
    grouping: Grouping,
    links: Option<&'l Links>,
    /// The start that all namespaces, or all packages, have. It says nothing, so it is not shown.
    shared: usize,
}

/// How many parts all of these names start with.
fn shared<'n>(mut names: impl Iterator<Item = &'n str>, separator: char) -> usize {
    let Some(first) = names.next() else {
        return 0;
    };
    let first: Vec<_> = first.split(separator).collect();
    names.fold(first.len(), |count, name| {
        let same = first.iter().zip(name.split(separator));
        same.take(count)
            .take_while(|(one, other)| *one == other)
            .count()
    })
}

impl<'l> Levels<'l> {
    fn new(list: &List, runner: Runner, grouping: Grouping, links: Option<&'l Links>) -> Self {
        let cases = list.cases.iter();
        let shared = match runner {
            // The last part of a package is its name.
            Runner::Go => shared(cases.filter_map(Case::suite), '/').saturating_sub(1),
            // A class without a namespace leaves nothing to share.
            _ => shared(
                cases.map(|case| {
                    case.group()
                        .rsplit_once('\\')
                        .map_or("", |(space, _)| space)
                }),
                '\\',
            ),
        };
        Self {
            runner,
            grouping,
            links,
            shared,
        }
    }

    /// The groups above a test, from the outside.
    fn of(&self, case: &Case) -> Vec<Level> {
        let levels = match self.grouping {
            Grouping::Structure => self.structure(case),
            Grouping::Directory => self.directory(case),
        };
        let shown = levels.into_iter().filter(|level| !level.label.is_empty());
        shown.collect()
    }

    fn structure(&self, case: &Case) -> Vec<Level> {
        let kit = self.runner.kit();
        let suite = case.suite().filter(|suite| !suite.is_empty());
        let own = kit.levels(case).into_iter();
        own.map(|name| {
            let mut level = Level::new(name);
            level.suite = suite == Some(name);
            if level.suite {
                level.label = if self.runner == Runner::Go {
                    self.unshared(name, "/")
                } else {
                    kit.suite_label(name)
                };
            } else if case.group().contains('\\') && case.group() != name && name.contains('\\')
                || case.group().starts_with(&format!("{name}\\"))
            {
                // The namespace of a class.
                level.label = self.unshared(name, "\\");
            }
            level
        })
        .collect()
    }

    fn unshared(&self, name: &str, separator: &str) -> String {
        let parts = name.split(separator).skip(self.shared);
        parts.collect::<Vec<_>>().join(separator)
    }

    fn directory(&self, case: &Case) -> Vec<Level> {
        let kit = self.runner.kit();
        let own = kit.levels(case);
        let suite = case.suite().unwrap_or_default();
        let (path, rest) = match (&case.file, kit.place(case)) {
            (Some(file), _) => {
                let here = self.links.and_then(|links| links.project_path(file));
                (here.unwrap_or_else(|| file.clone()), &[][..])
            }
            // The directory of a package.
            (None, Some(place)) if place == suite => (self.unshared(place, "/"), &[][..]),
            (None, Some(place)) => (place.to_owned(), own.get(1..).unwrap_or_default()),
            (None, None) => (String::new(), own.as_slice()),
        };
        let path = path.replace('\\', "/");
        let parts = path.split('/').filter(|part| !matches!(*part, "" | "."));
        let mut levels: Vec<_> = parts.map(Level::new).collect();
        // Several packages can have a file with this name.
        if case.file.is_none()
            && !suite.is_empty()
            && suite != kit.place(case).unwrap_or_default()
            && let Some(file) = levels.last_mut()
        {
            file.label = format!("{} ({})", file.name, kit.suite_label(suite));
            suite.clone_into(&mut file.name);
        }
        levels.extend(rest.iter().map(|name| Level::new(name)));
        levels
    }
}

impl Tree {
    pub(super) fn new(
        list: &List,
        runner: Runner,
        grouping: Grouping,
        links: Option<&Links>,
    ) -> Self {
        let mut tree = Self::default();
        let mut known: HashMap<String, usize> = HashMap::new();
        let levels = Levels::new(list, runner, grouping, links);
        for (index, case) in list.cases.iter().enumerate() {
            let mut key = String::new();
            let mut parent: Option<usize> = None;
            for Level { name, label, suite } in levels.of(case) {
                key.push('\n');
                key.push_str(&name);
                let at = if let Some(at) = known.get(&key) {
                    *at
                } else {
                    let at = tree.nodes.len();
                    known.insert(key.clone(), at);
                    tree.nodes.push(Node {
                        key: key.clone(),
                        suite: suite.then_some(name),
                        label,
                        counts: Counts::default(),
                        time: None,
                        children: Vec::new(),
                    });
                    tree.children(parent).push(Child::Node(at));
                    at
                };
                parent = Some(at);
            }
            tree.children(parent).push(Child::Case(index));
        }
        // Its tests end in another order each time.
        if runner == Runner::Cargo {
            tree.sort(&list.cases);
        }
        // Children come after their parents, so all of a node is known when it is reached.
        for at in (0..tree.nodes.len()).rev() {
            let (counts, time) = tree.sum(&tree.nodes[at].children, &list.cases);
            let node = &mut tree.nodes[at];
            node.counts = counts;
            let told = node.suite.as_ref().and_then(|suite| list.times.get(suite));
            node.time = told.copied().or(time);
        }
        tree.counts = tree.sum(&tree.roots, &list.cases).0;
        tree
    }

    /// Sorts what is below the suites by name, first the groups.
    fn sort(&mut self, cases: &[Case]) {
        let labels: Vec<_> = self.nodes.iter().map(|node| node.label.clone()).collect();
        for node in &mut self.nodes {
            node.children.sort_by_key(|child| match child {
                Child::Node(at) => (false, labels[*at].as_str()),
                Child::Case(at) => (true, cases[*at].name()),
            });
        }
    }

    fn children(&mut self, parent: Option<usize>) -> &mut Vec<Child> {
        match parent {
            Some(at) => &mut self.nodes[at].children,
            None => &mut self.roots,
        }
    }

    fn sum(&self, children: &[Child], cases: &[Case]) -> (Counts, Option<Duration>) {
        let mut counts = Counts::default();
        let mut time = Some(Duration::ZERO);
        for child in children {
            let (one, took) = match child {
                Child::Node(at) => (self.nodes[*at].counts, self.nodes[*at].time),
                // Nothing that did not run took any time.
                Child::Case(at) if cases[*at].status.is_skip() => {
                    (Counts::of(&cases[*at]), Some(Duration::ZERO))
                }
                Child::Case(at) => (Counts::of(&cases[*at]), cases[*at].time),
            };
            counts.add(one);
            time = time.zip(took).map(|(time, took)| time + took);
        }
        (counts, time)
    }

    /// Whether a group is open until the person decides: with failures or running tests in it,
    /// and when nothing failed, in a small project or at the top.
    fn opens(&self, node: usize, depth: u16) -> bool {
        const SMALL: usize = 60;
        let counts = self.nodes[node].counts;
        counts.failed > 0
            || counts.running > 0
            || self.counts.failed == 0 && (depth == 0 || self.counts.all() <= SMALL)
    }

    /// The tests of a group, in their order.
    pub(super) fn cases(&self, node: usize) -> Vec<usize> {
        let mut cases = Vec::new();
        let mut left: Vec<Child> = vec![Child::Node(node)];
        while let Some(child) = left.pop() {
            match child {
                Child::Node(at) => left.extend(self.nodes[at].children.iter().rev()),
                Child::Case(at) => cases.push(at),
            }
        }
        cases
    }
}

/// What is shown of the tree.
#[derive(Debug, Default)]
pub(super) struct Shown {
    /// Kinds of results that are left out.
    pub hides: Hides,
    /// In lower case.
    pub search: String,
    /// What the person opened or closed, by the key of a group or the ID of a test.
    pub folds: HashMap<String, bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each filter is switched on its own"
)]
pub(super) struct Hides {
    pub passed: bool,
    pub failed: bool,
    pub skipped: bool,
    pub unknown: bool,
}

impl Hides {
    fn shows(self, status: Status) -> bool {
        !match status {
            _ if status.is_pass() => self.passed,
            _ if status.is_failure() => self.failed,
            _ if status.is_skip() => self.skipped,
            Status::Unknown => self.unknown,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Item {
    Group(usize),
    /// A case, or one of its data sets.
    Test(usize, Option<usize>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Row {
    pub depth: u16,
    pub item: Item,
    /// Whether what is below it is shown, if it has anything.
    pub open: Option<bool>,
}

impl Shown {
    /// The data sets of a test are shown when one of them failed, until the person decides.
    pub(super) fn is_open(&self, key: &str, by_default: bool) -> bool {
        !self.search.is_empty() || self.folds.get(key).copied().unwrap_or(by_default)
    }

    fn finds(&self, case: &Case) -> bool {
        self.search.is_empty()
            || case.id.to_lowercase().contains(&self.search)
            || case.name().to_lowercase().contains(&self.search)
    }

    pub(super) fn rows(&self, tree: &Tree, cases: &[Case]) -> Vec<Row> {
        let mut rows = Vec::new();
        self.below(tree, cases, &tree.roots, 0, &mut rows);
        rows
    }

    fn below(
        &self,
        tree: &Tree,
        cases: &[Case],
        children: &[Child],
        depth: u16,
        rows: &mut Vec<Row>,
    ) {
        for child in children {
            match *child {
                Child::Node(at) => {
                    let node = &tree.nodes[at];
                    let open = self.is_open(&node.key, tree.opens(at, depth));
                    let start = rows.len();
                    rows.push(Row {
                        depth,
                        item: Item::Group(at),
                        open: Some(open),
                    });
                    self.below(tree, cases, &node.children, depth + 1, rows);
                    if rows.len() == start + 1 {
                        // Nothing in it is shown.
                        rows.pop();
                    } else if !open {
                        rows.truncate(start + 1);
                    }
                }
                Child::Case(at) => self.case(&cases[at], at, depth, rows),
            }
        }
    }

    fn case(&self, case: &Case, at: usize, depth: u16, rows: &mut Vec<Row>) {
        let named = self.finds(case);
        let row = |set: Option<usize>, open| Row {
            depth: depth + u16::from(set.is_some()),
            item: Item::Test(at, set),
            open,
        };
        if case.sets.is_empty() {
            if named && self.hides.shows(case.status) {
                rows.push(row(None, None));
            }
            return;
        }
        let sets = case.sets.iter().enumerate().filter(|(_, set)| {
            let found = named || set.label.to_lowercase().contains(&self.search);
            found && self.hides.shows(set.status)
        });
        let sets: Vec<_> = sets.map(|(set, _)| row(Some(set), None)).collect();
        if sets.is_empty() && !(named && self.hides.shows(case.status)) {
            return;
        }
        let open = self.is_open(&case.id, case.status.is_failure());
        rows.push(row(None, Some(open)));
        if open {
            rows.extend(sets);
        }
    }

    /// The failed tests and data sets, also those in closed groups, with the groups above them.
    pub(super) fn failures(tree: &Tree, cases: &[Case]) -> Vec<(Key, Vec<String>)> {
        let mut failures = Vec::new();
        let mut above = Vec::new();
        Self::failures_below(tree, cases, &tree.roots, &mut above, &mut failures);
        failures
    }

    fn failures_below(
        tree: &Tree,
        cases: &[Case],
        children: &[Child],
        above: &mut Vec<String>,
        failures: &mut Vec<(Key, Vec<String>)>,
    ) {
        for child in children {
            match *child {
                Child::Node(at) if tree.nodes[at].counts.failed > 0 => {
                    let node = &tree.nodes[at];
                    above.push(node.key.clone());
                    Self::failures_below(tree, cases, &node.children, above, failures);
                    above.pop();
                }
                Child::Case(at) if cases[at].status.is_failure() => {
                    let case = &cases[at];
                    let mut sets = case.sets.iter().filter(|set| set.status.is_failure());
                    let mut key = |set: Option<String>| {
                        let mut above = above.clone();
                        if set.is_some() {
                            above.push(case.id.clone());
                        }
                        failures.push(((case.id.clone(), set), above));
                    };
                    match sets.next() {
                        None => key(None),
                        Some(first) => {
                            for set in std::iter::once(first).chain(sets) {
                                key(Some(set.label.clone()));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests;
