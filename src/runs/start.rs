//! Starts runs beside each other. What runs already is started again only after a question, and
//! only once it has ended completely.

use super::{Chosen, launch, name_of, quote, script, steps};
use crate::dialog::{Answer, Confirm};
use crate::execution::{Console, Finished, Key, Restart, RunId, Start, Started, Tab};
use crate::run_targets::Launcher;
use crate::testing::Pick;
use crate::workspace::RunConfig;
use crate::{App, Closing, Context, RichText, RunTarget};
use std::collections::BTreeMap;

impl Start {
    /// A start with what the project has now.
    pub(crate) fn new(key: Key, config: RunConfig) -> Self {
        Self {
            key,
            config,
            kept: None,
            picks: Vec::new(),
            tab: None,
            fix: None,
        }
    }
}

/// What runs a target of the Makefile.
pub(crate) fn make_config(target: &str) -> RunConfig {
    RunConfig {
        name: format!("make {target}"),
        program: "make".into(),
        args: quote(target),
        directory: ".".into(),
        ..RunConfig::default()
    }
}

impl App {
    pub(crate) fn run_task(&mut self, ctx: &Context) {
        self.launch_config(RunTarget::Configured(self.task), ctx);
    }

    pub(crate) fn launch_config(&mut self, target: RunTarget, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let start = match target {
            RunTarget::Configured(index) => {
                let config = workspace.runs.get(index);
                config.map(|config| Start::new(Key::Config(Chosen::of(config)), config.clone()))
            }
            RunTarget::ActiveFile => {
                let tab = self.active.and_then(|index| self.tabs.get(index));
                tab.filter(|tab| !tab.dirty() && !tab.saving())
                    .and_then(|tab| script(&tab.relative))
                    .map(|config| Start::new(Key::Script(config.name.clone()), config))
            }
        };
        if let Some(start) = start {
            self.start_run(start, ctx);
        }
    }

    pub(crate) fn run_make(&mut self, target: &str, ctx: &Context) {
        let start = Start::new(Key::Make(target.into()), make_config(target));
        self.start_run(start, ctx);
    }

    /// Starts the run of a tab again: as its configuration is now, or as it was when the project
    /// does not have it any more.
    pub(crate) fn run_again(&mut self, id: RunId, ctx: &Context) {
        self.run_picked_again(id, Vec::new(), ctx);
    }

    /// The same for only some of its tests.
    pub(crate) fn run_picked_again(&mut self, id: RunId, picks: Vec<Pick>, ctx: &Context) {
        let (Some(workspace), Some(tab)) = (&self.workspace, self.execution.runs.tab(id)) else {
            return;
        };
        let what = &tab.what;
        let mut start = Start::new(what.key.clone(), what.config.clone());
        start.tab = Some(id);
        start.picks = picks;
        if let Key::Config(chosen) = &what.key {
            if let Some(at) = chosen.position(&workspace.runs) {
                start.config = workspace.runs[at].clone();
                start.key = Key::Config(Chosen::of(&start.config));
            } else {
                start.kept = Some((what.variables.clone(), what.targets.clone()));
            }
        }
        self.start_run(start, ctx);
    }

    /// Starts a run, or asks first when it goes already.
    pub(crate) fn start_run(&mut self, start: Start, ctx: &Context) {
        let runs = &self.execution.runs;
        let Some(workspace) = &self.workspace else {
            return;
        };
        if self.closing == Closing::Ending
            || runs.asking.is_some()
            || runs.confirming.is_some()
            || runs.restarts(&start.key, &workspace.runs)
        {
            return;
        }
        let way = runs.in_the_way(&start, &workspace.runs);
        if way.is_empty() {
            // The agent runs it again without a question.
            if start.fix.is_none() && self.run_panel.memory.asks(&name_of(&start.key)) {
                self.execution.runs.confirming = Some(start);
            } else {
                self.begin_run(start, true, ctx);
            }
            return;
        }
        // Nothing is ended for a run that cannot start.
        let (launcher, variables) = self.surroundings(&start);
        if let Err(error) = steps(&launcher, &start.config, &variables) {
            self.status = format!("{}: {error}", start.config.name);
            return;
        }
        if runs.are_stopping(&way) {
            // The person stopped it already.
            self.execution.runs.restart(start, way);
        } else {
            self.execution.runs.asking = Some(start);
        }
    }

    /// The answer to the question whether to restart what runs.
    pub(crate) fn answer_restart(&mut self, restart: bool, ctx: &Context) {
        let Some(start) = self.execution.runs.asking.take().filter(|_| restart) else {
            return;
        };
        let Some(workspace) = &self.workspace else {
            return;
        };
        let way = self.execution.runs.in_the_way(&start, &workspace.runs);
        if way.is_empty() {
            // It ended while the question was open.
            self.begin_run(start, true, ctx);
        } else {
            self.show_run(way[0]);
            self.execution.runs.restart(start, way);
        }
    }

    /// Where a run starts, and with which variables of the environment.
    fn surroundings(&self, start: &Start) -> (Launcher, BTreeMap<String, String>) {
        let mut launcher = match &self.workspace {
            Some(workspace) => self.launcher(workspace),
            None => Launcher::local(std::path::Path::new("")),
        };
        match &start.kept {
            None => (launcher, self.variables()),
            Some((variables, targets)) => {
                launcher.targets.clone_from(targets);
                (launcher, variables.clone())
            }
        }
    }

    /// Starts a run now. Returns whether it could be started; if not, the status bar says why.
    pub(crate) fn begin_run(&mut self, start: Start, show: bool, ctx: &Context) -> bool {
        let (launcher, variables) = self.surroundings(&start);
        let Start {
            key,
            config,
            picks,
            tab,
            fix,
            ..
        } = start;
        let Some(workspace) = &self.workspace else {
            return false;
        };
        let run = match launch(&launcher, &config, &variables, &picks, ctx) {
            Ok(run) => run,
            Err(error) => {
                self.status = format!("{}: {error}", config.name);
                return false;
            }
        };
        // Make says itself what it runs.
        let label = match key {
            Key::Make(_) => "",
            _ => config.name.as_str(),
        };
        let tests = run.tests;
        let console = Console::of_run(run.job, run.links, label);
        let what = Started {
            key,
            config,
            variables,
            targets: launcher.targets,
        };
        let held = self.fix.as_ref().and_then(|fix| fix.run);
        let runs = &mut self.execution.runs;
        let (id, gone) = runs.open(what, console, (tab, held), &workspace.runs);
        if let Some(opened) = runs.tab_mut(id) {
            let earlier = std::mem::replace(&mut opened.tests, tests);
            if let (Some(tests), Some(earlier)) = (&mut opened.tests, earlier) {
                tests.follow(earlier, &picks);
            }
        }
        if show {
            self.show_run(id);
        }
        if let Some(mut fix) = fix {
            fix.run = Some(id);
            self.fix = Some(fix);
        }
        self.keep_attached(&gone);
        true
    }

    /// Output that was attached for the agent stays the one that the person attached.
    pub(crate) fn keep_attached(&mut self, gone: &[Tab]) {
        for tab in gone {
            for chip in &mut self.agent_chips {
                chip.keep(tab.id, tab.console.log());
            }
        }
    }

    /// Closes the tab of an ended run. The one that the agent repairs stays.
    pub(crate) fn close_run(&mut self, id: RunId) {
        if self.is_being_fixed(id) {
            return;
        }
        let closed = self.execution.runs.close(id);
        self.keep_attached(closed.as_slice());
    }

    /// Takes what the programs wrote, and goes on after those that ended.
    pub(crate) fn poll_programs(&mut self, ctx: &Context) {
        let finished = self.execution.poll(ctx);
        if finished.is_empty() {
            return;
        }
        self.git.wanted = true;
        // It may have installed what the project runs, where nothing is watched.
        self.request_detection(ctx);
        for Finished {
            run,
            result,
            stopped,
        } in finished
        {
            let Some(id) = run else {
                if !stopped {
                    let last = self.command_history.entries().last();
                    self.views.failed_command = last.filter(|_| !result.success()).cloned();
                }
                continue;
            };
            self.remember_run(id);
            self.run_finished(id, &result, stopped, ctx);
            for restart in self.execution.runs.ended(id, &result) {
                self.go_on_with(restart, ctx);
            }
        }
    }

    /// Keeps how a run ended, for the list of the Run panel.
    fn remember_run(&mut self, id: RunId) {
        let Some(tab) = self.execution.runs.tab(id) else {
            return;
        };
        let (name, state) = (name_of(&tab.what.key), tab.console.state());
        let took = tab.console.time().unwrap_or_default();
        let memory = &mut self.run_panel.memory;
        memory.add(name, crate::history::now(), took, state);
        self.persist_session();
    }

    fn go_on_with(&mut self, restart: Restart, ctx: &Context) {
        if restart.refused {
            let name = &restart.start.config.name;
            self.status = t!("runs.restart.refused", name = name).into_owned();
        } else {
            self.begin_run(restart.start, true, ctx);
        }
    }

    /// Asks whether to restart what runs.
    pub(crate) fn restart_window(&mut self, ctx: &Context) {
        let Some(start) = &self.execution.runs.asking else {
            return;
        };
        let name = &start.config.name;
        let question = Confirm::new(
            "run-restart",
            t!("runs.restart.title", name = name),
            t!("runs.restart.confirm"),
        );
        let answer = question.show(ctx, |ui| {
            ui.label(t!("runs.restart.text"));
            if matches!(start.key, Key::Config(_)) {
                ui.label(RichText::new(t!("runs.restart.hint")).color(crate::pal().muted));
            }
        });
        if let Some(answer) = answer {
            self.answer_restart(answer == Answer::Confirm, ctx);
        }
    }
}

#[cfg(test)]
mod tests;
