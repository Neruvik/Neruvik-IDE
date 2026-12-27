//! What a person can ask the explorer to do, and how its results arrive.

use super::explorer::{Active, Finding, Linked, List, Place, Wanted};
use super::open::Sought;
use super::runner::{Ending, Pick, Project, Runner};
use super::session::{Order, Session, Update, Work};
use super::{Set, Source, tail};
use crate::output_links::Links;
use crate::run_targets::depends;
use crate::workspace::JobResult;
use crate::{App, Context, PathBuf};
use neruvik_plugin_api::targets::Directory;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

/// How long taking results may hold up one frame.
const FRAME: Duration = Duration::from_millis(6);

impl App {
    /// Where the tests of a runner run: what the person chose, or where the project already runs
    /// the same program.
    pub(crate) fn test_place(&self, runner: Runner) -> Place {
        if !runner.travels() {
            return Place::Local;
        }
        if let Some(place) = &self.tests.choice.place {
            return place.clone();
        }
        let word = runner.kit().program();
        let runs = self.workspace.iter().flat_map(|workspace| &workspace.runs);
        let mut same = runs.filter(|config| {
            let words = config
                .args
                .split_whitespace()
                .chain([config.program.as_str()]);
            words
                .map(|it| it.trim_matches(['"', '\'']))
                .any(|it| it.rsplit(['/', '\\']).next() == Some(word))
        });
        let target = same.next().and_then(|config| config.target.clone());
        target.map_or(Place::Local, Place::Target)
    }

    /// Look at the project when the panel is shown, and list its tests once the person has opened
    /// the panel in this project. A target is not touched for that: it could have to be started.
    pub(crate) fn open_tests(&mut self, ctx: &Context) {
        if !self.tests.loaded {
            self.find_runners(false, ctx);
        } else if std::mem::take(&mut self.tests.due)
            && let Some(runner) = self.tests.runner
        {
            self.show_list(runner, ctx);
        }
    }

    /// List the project's tests.
    pub(crate) fn discover_tests(&mut self, ctx: &Context) {
        self.find_runners(true, ctx);
    }

    fn find_runners(&mut self, asked: bool, ctx: &Context) {
        if self.tests.active.is_some() {
            self.status = t!("testing.already_running").into_owned();
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.tests.loaded = true;
        if let Some(finding) = &mut self.tests.finding {
            finding.asked |= asked;
            return;
        }
        let (sender, found) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Runner::detect(&root));
            ctx.request_repaint();
        });
        self.tests.finding = Some(Finding { found, asked });
    }

    fn poll_finding(&mut self, ctx: &Context) {
        let Some(finding) = &self.tests.finding else {
            return;
        };
        let runners = match finding.found.try_recv() {
            Ok(runners) => runners,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Vec::new(),
        };
        let asked = finding.asked;
        self.tests.finding = None;
        self.tests.runners = runners;
        let tests = &mut self.tests;
        let wanted = tests.wanted.as_ref();
        let of_file = wanted.and_then(|wanted| {
            let text = wanted.text.as_str();
            let runner = tests.runner_of(&wanted.path, text)?;
            tests.runners.contains(&runner).then_some(runner)
        });
        let kept = tests.choice.runner.as_deref().and_then(Runner::named);
        let here = |runner: &Runner| tests.runners.contains(runner);
        tests.runner = of_file
            .or(tests.runner.filter(here))
            .or(kept.filter(here))
            .or(tests.runners.first().copied());
        let Some(runner) = tests.runner else {
            tests.wanted = None;
            tests.error = Some(t!("testing.error.no_runner").into_owned());
            return;
        };
        tests.error = None;
        if tests.wanted.is_some() && of_file.is_none() {
            // The project has no runner for the file of this test.
            tests.wanted = None;
            self.status = t!("testing.error.no_runner").into_owned();
            return;
        }
        if asked || self.tests.entered() && self.test_place(runner) == Place::Local {
            self.list_tests(runner, ctx);
        }
    }

    fn list_tests(&mut self, runner: Runner, ctx: &Context) {
        self.tests.list_mut(runner).loaded = true;
        self.start_tests(runner, None, ctx);
    }

    /// Show the tests of another runner. What runs goes on.
    pub(crate) fn choose_runner(&mut self, runner: Runner, ctx: &Context) {
        self.tests.runner = Some(runner);
        self.tests.choice.runner = Some(runner.name().to_owned());
        self.persist_session();
        self.show_list(runner, ctx);
    }

    /// Run the tests somewhere else. The results from before say nothing about that place.
    pub(crate) fn choose_test_place(&mut self, place: Place, ctx: &Context) {
        self.tests.choice.place = Some(place);
        self.persist_session();
        let lists = &mut self.tests.lists;
        lists.retain(|runner, _| !runner.travels());
        if let Some(runner) = self.tests.runner {
            self.show_list(runner, ctx);
        }
    }

    fn show_list(&mut self, runner: Runner, ctx: &Context) {
        let known = self.tests.lists.get(&runner).is_some_and(|it| it.loaded);
        if !known && !self.tests.busy() && self.test_place(runner) == Place::Local {
            self.list_tests(runner, ctx);
        }
    }

    /// Run these tests of the shown runner, or all of them when there are none.
    pub(crate) fn run_tests(&mut self, picks: Vec<Pick>, ctx: &Context) {
        if let Some(runner) = self.tests.runner {
            self.run_tests_of(runner, picks, ctx);
        }
    }

    fn run_tests_of(&mut self, runner: Runner, picks: Vec<Pick>, ctx: &Context) {
        if self.tests.busy() {
            self.status = t!("testing.already_running").into_owned();
            return;
        }
        let list = self.tests.list_mut(runner);
        if runner.kit().is_exact() && list.version.is_none() {
            self.tests.after = Some(picks);
            self.list_tests(runner, ctx);
            return;
        }
        self.start_tests(runner, Some(picks), ctx);
    }

    fn start_tests(&mut self, runner: Runner, picks: Option<Vec<Pick>>, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let place = self.test_place(runner);
        let launcher = self.launcher(workspace);
        let variables = if runner.travels() {
            self.variables()
        } else {
            BTreeMap::new()
        };
        let listing = picks.is_none();
        let list = self.tests.list_mut(runner);
        list.changes += 1;
        list.error = None;
        list.command.clear();
        if let Place::Target(id) = &place
            && let Some(problem) = launcher.problem(id)
        {
            // Nothing runs on this computer instead.
            list.error = Some(t!("testing.error.target", problem = problem).into_owned());
            self.tests.wanted = None;
            self.tests.after = None;
            return;
        }
        let about = match &place {
            Place::Local => String::new(),
            Place::Target(id) => format!("{id}\n{}", depends(&launcher.targets, id, true)),
        };
        // Where files are is asked again with every list.
        if listing
            || list
                .links
                .as_ref()
                .is_none_or(|linked| linked.about != about)
        {
            let links = match &place {
                Place::Local => Links::here(&launcher.root, ".", ctx),
                Place::Target(id) => {
                    let start = Directory::Project(".".into());
                    Links::there(&launcher, id, start, ctx)
                }
            };
            list.links = Some(Linked { about, links });
        }
        if let Some(picks) = &picks {
            list.start(picks);
        }
        let order = Order {
            runner,
            work: picks.clone().map_or(Work::List, Work::Run),
            place,
            launcher,
            variables,
            version: list.version,
        };
        self.tests.active = Some(Active {
            runner,
            session: Session::start(order, ctx),
            picks,
            stopping: false,
        });
    }

    /// Ends the tests, also in their target. Asked again, it no longer waits for that.
    pub(crate) fn stop_tests(&mut self) {
        self.tests.wanted = None;
        self.tests.after = None;
        self.tests.finding = None;
        let Some(active) = &mut self.tests.active else {
            return;
        };
        if !active.stopping {
            active.stopping = true;
            active.session.stop();
            return;
        }
        let runner = active.runner;
        if let Some((name, ended)) = self.tests.leave() {
            self.leaving.add(name, ended);
        }
        self.tests.list_mut(runner).finish(false);
    }

    pub(crate) fn poll_tests(&mut self, ctx: &Context) {
        self.poll_finding(ctx);
        for list in self.tests.lists.values_mut() {
            if let Some(links) = list.links() {
                links.poll();
            }
        }
        self.poll_opening(ctx);
        if self.execution.runs.poll_tests(FRAME) {
            ctx.request_repaint();
        }
        let started = Instant::now();
        while let Some(active) = &self.tests.active {
            let Some(update) = active.session.next() else {
                return;
            };
            let listing = active.picks.is_none();
            let list = self.tests.lists.entry(active.runner).or_default();
            match update {
                Update::Command(command) => {
                    if active.runner.kit().shows_command() {
                        list.command = command;
                    }
                }
                Update::Started => {
                    if let Some(links) = list.links() {
                        links.started();
                    }
                }
                Update::Found(found) => {
                    if !listing {
                        list.take(found);
                    }
                }
                Update::Count(count) => {
                    if !listing {
                        list.count = Some(count);
                    }
                }
                Update::Ended(result, ending) => {
                    if let Some(active) = self.tests.active.take() {
                        self.tests_ended(&active, &result, *ending, ctx);
                    }
                }
            }
            if started.elapsed() > FRAME {
                ctx.request_repaint();
                return;
            }
        }
    }

    fn tests_ended(&mut self, active: &Active, result: &JobResult, ending: Ending, ctx: &Context) {
        let runner = active.runner;
        let kit = runner.kit();
        let wanted = self.tests.wanted.take();
        let after = self.tests.after.take();
        // Without it the runner did not start, and would not start again.
        let ready = !kit.is_exact() || ending.version.is_some();
        let project = Project {
            root: self
                .workspace
                .as_ref()
                .map_or_else(PathBuf::new, |workspace| workspace.root().to_path_buf()),
            version: ending.version,
            ..Project::default()
        };
        let list = self.tests.list_mut(runner);
        list.changes += 1;
        list.version = ending.version.or(list.version);
        list.said = ending.said;
        if let Some(links) = list.links() {
            links.ended();
        }
        let stopped = result.was_stopped();
        // The place of the tests, and not a test, is to blame.
        let elsewhere = match result {
            JobResult::NotStarted(message) | JobResult::TargetFailed(message) => {
                Some(t!("testing.error.target", problem = message).into_owned())
            }
            _ => None,
        };
        let told = elsewhere.is_some();
        list.error = elsewhere.or(ending.problem);
        if active.picks.is_none() {
            list.note = ending.note;
        }
        if let Some(picks) = &active.picks {
            let some = !ending.found.is_empty();
            list.take(ending.found);
            let missing = list.finish(ending.whole);
            list.stopped = stopped;
            let telling = missing > 0 && (kit.is_exact() || !result.success());
            if !stopped && list.error.is_none() && (telling || !some && !result.success()) {
                // Often a build error and not a test: the person sees what the runner said.
                list.error = Some(
                    t!(
                        "testing.error.not_run",
                        command = tail(&kit.line(&project, picks), 600),
                        status = result,
                        output = tail(&list.said, 3000)
                    )
                    .into_owned(),
                );
            }
            let (passed, failed, _) = list.counts();
            self.status = if stopped {
                t!("testing.stopped").into_owned()
            } else {
                t!("testing.summary", passed = passed, failed = failed).into_owned()
            };
            return;
        }
        if stopped || told {
            return;
        }
        let empty = ending.found.is_empty();
        if empty && list.error.is_none() {
            list.error = Some(
                t!(
                    "testing.error.no_tests",
                    runner = runner.name(),
                    status = result,
                    output = tail(&list.said, 1500)
                )
                .into_owned(),
            );
        }
        // Without a list the tests from before can still be run.
        if !empty || !kit.is_exact() {
            list.relist(ending.found, !kit.lists_sets());
        }
        if let Some(picks) = after.filter(|_| ready) {
            self.start_tests(runner, Some(picks), ctx);
        } else if let Some(wanted) = wanted
            && !(ready && self.run_wanted(runner, &wanted, ctx))
        {
            self.status = t!("testing.unknown_test", name = wanted.spot.name).into_owned();
        }
    }

    /// The test whose gutter mark was clicked in the active tab.
    pub(crate) fn run_test_at(&mut self, line: usize, ctx: &Context) {
        let Some(tab) = self.active.map(|index| &self.tabs[index]) else {
            return;
        };
        let Some(runner) = self.tests.runner_of(&tab.relative, &tab.text) else {
            return;
        };
        let spots = self.tests.spots(runner, &tab.relative, &tab.text);
        let Some(spot) = spots.iter().find(|spot| spot.line == line) else {
            return;
        };
        let wanted = Wanted {
            path: tab.relative.clone(),
            spot: spot.clone(),
            text: tab.text.clone(),
        };
        self.panels.show(crate::Dock::Tests);
        self.tests.entered = true;
        let listing = (self.tests.active.as_ref()).is_some_and(|active| {
            active.runner == runner && active.picks.is_none() && !active.stopping
        });
        if listing || self.tests.finding.is_some() {
            self.tests.wanted = Some(wanted);
            if let Some(finding) = &mut self.tests.finding {
                finding.asked = true;
            }
            return;
        }
        if self.tests.busy() {
            self.status = t!("testing.already_running").into_owned();
            return;
        }
        // The panel shows what runs.
        if self.tests.runners.contains(&runner) {
            self.tests.runner = Some(runner);
        }
        let listed = |list: &List| list.case_for(runner, &wanted.path, &wanted.spot).is_some();
        if !self.tests.lists.get(&runner).is_some_and(listed)
            || !self.run_wanted(runner, &wanted, ctx)
        {
            self.tests.wanted = Some(wanted);
            self.discover_tests(ctx);
        }
    }

    /// Runs a test from the text of a file. When the text alone tells its name it need not be in
    /// the list, which one broken test elsewhere can empty.
    fn run_wanted(&mut self, runner: Runner, wanted: &Wanted, ctx: &Context) -> bool {
        let list = self.tests.list_mut(runner);
        let case = list.case_for(runner, &wanted.path, &wanted.spot);
        let known = case.map(|case| (case.id.clone(), case.file.clone()));
        let (id, file) = match (known, &wanted.spot.id) {
            (Some(known), _) => known,
            (None, Some(id)) if list.cases.is_empty() => (id.clone(), None),
            _ => return false,
        };
        let file = file.or_else(|| list.links()?.target_path(&wanted.path));
        let pick = Pick {
            file,
            ..Pick::whole(id)
        };
        self.tests.view.choose(pick.id.clone(), None);
        self.run_tests_of(runner, vec![pick], ctx);
        true
    }

    /// The results of a source. A run has what leads from its output to the files beside them, and
    /// a list of the explorer has it inside.
    fn results(&mut self, source: Source) -> Option<(Runner, &mut List, Option<&mut Links>)> {
        match source {
            Source::Explorer => {
                let runner = self.tests.runner?;
                Some((runner, self.tests.lists.get_mut(&runner)?, None))
            }
            Source::Run(id) => {
                let tab = self.execution.runs.tab_mut(id)?;
                let tests = tab.tests.as_mut()?;
                Some((tests.runner, &mut tests.list, tab.console.linked().1))
            }
        }
    }

    /// The agent fixes the code so the failed test passes, in the Execute mode.
    pub(crate) fn fix_test(
        &mut self,
        source: Source,
        (id, set): (&str, Option<&str>),
        ctx: &Context,
    ) {
        if let Some((label, request)) = self.fix_request(source, id, set) {
            let _ = self.start_work(label, &request, crate::agent::Followup::ShowAgent, ctx);
        }
    }

    /// What the agent is asked to do about a failed test, with the label for the person.
    pub(super) fn fix_request(
        &mut self,
        source: Source,
        id: &str,
        set: Option<&str>,
    ) -> Option<(String, String)> {
        let (place, config) = match source {
            Source::Explorer => (self.test_place(self.tests.runner?), None),
            Source::Run(run) => {
                let config = &self.execution.runs.tab(run)?.what.config;
                let place = config.target.clone().map_or(Place::Local, Place::Target);
                (place, Some(config.clone()))
            }
        };
        let target = match &place {
            Place::Local => None,
            Place::Target(id) => {
                let mut targets = self.run_targets.iter();
                let target = targets.find(|target| target.saved.id == *id);
                Some(target.map_or_else(String::new, |it| it.saved.name.clone()))
            }
        };
        let root = self.workspace.as_ref().map(|it| it.root().to_path_buf());
        let (runner, list, links) = self.results(source)?;
        let case = list.case(id).cloned()?;
        let project = Project {
            root: root.unwrap_or_default(),
            version: list.version,
            ..Project::default()
        };
        let command = list.command.clone();
        let sets = case.sets.iter().filter(|it| match set {
            Some(set) => it.label == set,
            None => it.status.is_failure(),
        });
        let sets: Vec<&Set> = sets.collect();
        let mut printed = case.output.clone();
        for set in &sets {
            printed.push_str(&format!("[{}]\n{}\n", set.label, set.output));
        }
        // The agent works on the files here.
        let links = match source {
            Source::Explorer => list.links(),
            Source::Run(_) => links,
        };
        let printed = links.map_or(printed.clone(), |links| {
            let lines = printed.lines().map(|line| links.here_line(line));
            lines.collect::<Vec<_>>().join("\n")
        });
        let pick = Pick {
            set: set.map(str::to_owned),
            ..Pick::whole(id)
        };
        let line = runner.kit().line(&project, std::slice::from_ref(&pick));
        let check = match target {
            None => format!("Check the result with the command `{line}`."),
            Some(name) => {
                let how = if command.is_empty() {
                    String::new()
                } else {
                    let command = tail(&command, 2000);
                    format!(" Neruvik last started it there with `{command}`.")
                };
                format!(
                    "The tests run in the run target `{name}`, not on this computer. Check the result there with the command `{line}`.{how}"
                )
            }
        };
        // The person can have configured options and variables that matter.
        let check = match config {
            Some(config) => format!(
                "{check} The person ran it with the run configuration `{}`: `{} {}`.",
                config.name, config.program, config.args
            ),
            None => check,
        };
        let name = match set {
            Some(set) => format!("{id} with data set {set}"),
            None => id.to_owned(),
        };
        let request = format!(
            "The test `{name}` fails. Fix the code so that it passes; change the test itself only when it is clearly wrong. \
{check}\n\nWhat the test printed:\n```\n{}\n```",
            tail(&printed, 6000)
        );
        let label = t!("testing.fix_label", name = case.name()).into_owned();
        Some((label, request))
    }

    /// Open the file and line of a test.
    pub(crate) fn open_test(&mut self, source: Source, id: &str) {
        self.tests.opening = Some((source, id.to_owned()));
    }

    fn poll_opening(&mut self, ctx: &Context) {
        if let Some(opened) = &self.tests.opened {
            match opened.try_recv() {
                Err(TryRecvError::Empty) => {}
                found => {
                    self.tests.opened = None;
                    if let Ok(Some((path, line))) = found {
                        self.panels.maximized = false;
                        self.open_at(&path, crate::language::Position { line, character: 0 });
                    } else {
                        self.status = t!("testing.file_not_found").into_owned();
                    }
                }
            }
        }
        let Some((source, id)) = self.tests.opening.take() else {
            return;
        };
        let Some((runner, list, links)) = self.results(source) else {
            return;
        };
        let Some(case) = list.case(&id).cloned() else {
            return;
        };
        let links = match source {
            Source::Explorer => list.links(),
            Source::Run(_) => links,
        };
        let file = match (&case.file, links) {
            (Some(file), Some(links)) => match links.project_path(file) {
                Some(file) => Some(file),
                // The paths of the target are still being found out.
                None if links.is_looking() => {
                    self.tests.opening = Some((source, id));
                    return;
                }
                None => {
                    self.status = t!("testing.file_outside", file = file).into_owned();
                    return;
                }
            },
            _ => None,
        };
        let Some(workspace) = &self.workspace else {
            return;
        };
        let sought = Sought {
            root: workspace.root().to_path_buf(),
            files: workspace.files.clone(),
            runner,
            case,
            file,
        };
        let (sender, opened) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(sought.find());
            ctx.request_repaint();
        });
        self.tests.opened = Some(opened);
    }
}
