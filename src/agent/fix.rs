//! The fix loop: the agent repairs a failing run configuration, which then runs again.

use super::{
    Access, App, Context, Key, Purpose, RichText, RunConfig, RunId, Ui, fix_prompt, fixes, pal,
    runs, specs,
};
use crate::button::ActionButton;
use crate::execution::Start;

pub const ATTEMPTS: usize = 3;

pub struct FixLoop {
    pub(crate) key: Key,
    pub config: RunConfig,
    /// Its last run. The agent gets the output of this one.
    pub(crate) run: Option<RunId>,
    pub attempt: usize,
    /// It runs now; otherwise the agent works.
    pub running: bool,
    pub task: Option<specs::TaskRef>,
}

impl App {
    /// Runs a configuration, and lets the agent repair the project while it fails.
    pub(super) fn run_and_fix(
        &mut self,
        key: Key,
        config: RunConfig,
        task: Option<specs::TaskRef>,
        ctx: &Context,
    ) {
        if self.refuses_second_fix() {
            return;
        }
        let mut start = Start::new(key.clone(), config.clone());
        start.fix = Some(FixLoop {
            key,
            config,
            run: None,
            attempt: 0,
            running: true,
            task,
        });
        self.start_run(start, ctx);
    }

    /// One loop goes at a time, as there is one agent.
    fn refuses_second_fix(&mut self) -> bool {
        let Some(fix) = self.fix.as_ref().or(self.execution.runs.coming_fix()) else {
            return false;
        };
        self.status = t!("agent.fix.busy", name = fix.config.name).into_owned();
        true
    }

    /// Runs again what the agent repaired, in its tab.
    pub(super) fn run_fixed(&mut self, ctx: &Context) {
        let (Some(fix), Some(workspace)) = (&mut self.fix, &self.workspace) else {
            return;
        };
        let going = self.execution.runs.going_of(&fix.key, &workspace.runs);
        if !going.is_empty() && !fix.config.allow_several {
            // The person started it meanwhile, and that run is not the loop's to end.
            self.status = t!("agent.fix.runs", name = fix.config.name).into_owned();
            self.fix = None;
            return;
        }
        fix.running = true;
        let mut start = Start::new(fix.key.clone(), fix.config.clone());
        start.tab = fix.run;
        // The person may look at another output.
        start.fix = self.fix.take();
        self.begin_run(start, false, ctx);
    }

    /// Lets the agent repair what a run that has ended shows.
    pub(crate) fn fix_run(&mut self, id: RunId, ctx: &Context) {
        if self.refuses_second_fix() {
            return;
        }
        let Some(tab) = self.execution.runs.tab(id) else {
            return;
        };
        self.fix = Some(FixLoop {
            key: tab.what.key.clone(),
            config: tab.what.config.clone(),
            run: Some(id),
            attempt: 0,
            running: false,
            task: None,
        });
        self.request_fix(ctx);
    }

    fn request_fix(&mut self, ctx: &Context) {
        let Some(fix) = &mut self.fix else {
            return;
        };
        fix.attempt += 1;
        fix.running = false;
        let label = t!(
            "agent.fix.label",
            name = fix.config.name,
            attempt = fix.attempt,
            max = ATTEMPTS
        )
        .into_owned();
        let task = fix.task.as_ref().map(|task| task.text.clone());
        let tab = fix.run.and_then(|run| self.execution.runs.tab(run));
        let output = tab.map_or("", |tab| tab.console.log());
        let request = fix_prompt(&fix.config, output, task.as_deref());
        if !self.start_agent(label, request, Access::Edit, Purpose::Fix, ctx) {
            self.fix = None;
        }
    }

    /// Whether the fix loop works on this run.
    pub(crate) fn is_being_fixed(&self, id: RunId) -> bool {
        self.fix.as_ref().is_some_and(|fix| fix.run == Some(id))
    }

    pub(crate) fn run_finished(
        &mut self,
        id: RunId,
        result: &crate::workspace::JobResult,
        stopped: bool,
        ctx: &Context,
    ) {
        use crate::workspace::JobResult;
        let own = self.is_being_fixed(id) && self.fix.as_ref().is_some_and(|fix| fix.running);
        if let JobResult::NotStarted(message) | JobResult::TargetFailed(message) = result {
            self.status.clone_from(message);
        }
        if !own {
            return;
        }
        if stopped {
            let name = self.fix.take().map_or_default(|fix| fix.config.name);
            self.status = t!("agent.fix.stopped", name = name).into_owned();
            return;
        }
        if matches!(
            result,
            JobResult::NotStarted(_) | JobResult::TargetFailed(_)
        ) {
            // There is nothing in the project for the agent to repair, and a program that may
            // still run in its target is not started again.
            self.fix = None;
            return;
        }
        let Some(fix) = &self.fix else {
            return;
        };
        let name = fix.config.name.clone();
        let attempts = fix.attempt;
        if result.success() {
            let task = self.fix.take().and_then(|fix| fix.task);
            self.status = if attempts == 0 {
                t!("agent.fix.passes", name = name).into_owned()
            } else {
                t!("agent.fix.passes_after", name = name, attempts = attempts).into_owned()
            };
            if let Some(task) = task {
                self.mark_spec_task(&task, true);
            }
        } else if attempts >= ATTEMPTS {
            self.fix = None;
            self.status = t!("agent.fix.gave_up", name = name, max = ATTEMPTS).into_owned();
        } else {
            self.request_fix(ctx);
        }
    }

    /// Runs and repairs the chosen configuration.
    pub(crate) fn fix_current_run(&mut self, ctx: &Context) {
        let workspace = self.workspace.as_ref();
        let config = workspace.and_then(|workspace| workspace.runs.get(self.task).cloned());
        let Some(config) = config else {
            self.status = t!("agent.fix.no_config").into_owned();
            return;
        };
        let key = Key::Config(runs::Chosen::of(&config));
        self.run_and_fix(key, config, None, ctx);
    }

    /// What the agent does or can do about the run whose output is shown.
    pub(crate) fn fix_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(tab) = self.execution.runs.shown() else {
            return;
        };
        let (id, name) = (tab.id, tab.title());
        let free = self.fix.is_none() && self.execution.runs.coming_fix().is_none();
        let mut stop = false;
        let mut start = false;
        if let Some(fix) = self.fix.as_ref().filter(|fix| fix.run == Some(id)) {
            ui.horizontal(|ui| {
                ui.spinner();
                let text = if fix.running {
                    t!("agent.fix.running", name = name).into_owned()
                } else {
                    t!("agent.fix.fixing", attempt = fix.attempt, max = ATTEMPTS).into_owned()
                };
                ui.label(RichText::new(text).color(pal().accent));
                stop = ui
                    .add(ActionButton::secondary(t!("agent.fix.stop")).toolbar())
                    .clicked();
            });
        } else if tab.console.blames_project() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("agent.fix.run_failed", name = name)).color(pal().amber));
                start = ui
                    .add_enabled(
                        self.agent_job.is_none() && free,
                        ActionButton::secondary(t!("agent.fix.button")).toolbar(),
                    )
                    .on_hover_text(t!("agent.fix.button.tooltip"))
                    .clicked();
            });
        }
        if stop {
            self.stop_fixing();
        }
        if start {
            self.fix_run(id, ctx);
        }
    }

    /// Says why a run of tests has no results, with the button for the agent.
    pub(crate) fn no_results_bar(&mut self, ui: &mut Ui, text: &str, ctx: &Context) {
        let Some(id) = self.execution.runs.shown().map(|tab| tab.id) else {
            return;
        };
        // The loop has a bar of its own.
        if self.is_being_fixed(id) {
            self.fix_bar(ui, ctx);
            return;
        }
        let free = self.agent_job.is_none()
            && self.fix.is_none()
            && self.execution.runs.coming_fix().is_none();
        let mut start = false;
        let size = egui::vec2(ui.available_width(), 32.0);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            let button = crate::ui::agent_button(ui, &t!("agent.fix.button"), free);
            start = button
                .on_hover_text(t!("agent.fix.button.tooltip"))
                .clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let label = egui::Label::new(RichText::new(text).color(pal().ink));
                crate::ui::error_mark(ui);
                ui.add(label.truncate()).on_hover_text(text);
            });
        });
        ui.add_space(4.0);
        if start {
            self.fix_run(id, ctx);
        }
    }

    /// Ends the loop: its run, or the agent when that one works.
    pub(crate) fn stop_fixing(&mut self) {
        let Some(fix) = self.fix.take() else {
            return;
        };
        if let Some(run) = fix.run.filter(|_| fix.running) {
            self.execution.runs.stop_for_good(run);
            return;
        }
        self.agent_job = None;
        if let Some(turn) = self
            .agent_turns
            .last_mut()
            .filter(|turn| turn.result.is_none())
        {
            turn.result = Some(crate::workspace::JobResult::Failed(
                t!("job.stopped_sentence").into_owned(),
            ));
        }
    }

    pub(crate) fn fix_problems(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let mut lines = Vec::new();
        for (uri, diagnostic) in self.diagnostic_entries() {
            if diagnostic.value["severity"]
                .as_u64()
                .is_some_and(|severity| severity > 1)
            {
                continue;
            }
            lines.push(fixes::problem_line(workspace.root(), uri, diagnostic.value));
        }
        if lines.is_empty() {
            self.status = t!("agent.fix.no_errors").into_owned();
            return;
        }
        lines.truncate(30);
        self.fix_error(&fixes::Source::Problems(lines), "", ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta (claude lub codex)"]
    fn fix_loop_repairs_a_failing_test_with_the_installed_agent() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(
            root.join("calc.py"),
            "def discount(total, percent):\n    return total - percent\n",
        )?;
        fs::write(
            root.join("test_calc.py"),
            "import unittest\nfrom calc import discount\n\nclass T(unittest.TestCase):\n    def test_ten_percent(self):\n        self.assertEqual(discount(200, 10), 180)\n",
        )?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.workspace.as_mut().unwrap().runs = vec![RunConfig {
            name: "Testy".into(),
            program: "python3".into(),
            args: "-m unittest -q".into(),
            ..RunConfig::default()
        }];
        app.task = 0;
        app.fix_current_run(&ctx);
        let deadline = Instant::now() + Duration::from_secs(300);
        while (app.fix.is_some()
            || app.agent_job.is_some()
            || app.execution.runs.going().next().is_some())
            && Instant::now() < deadline
        {
            app.poll(&ctx);
            std::thread::sleep(Duration::from_millis(50));
        }
        for turn in &app.agent_turns {
            println!(
                "{} [{}]\n{}\n{:?}",
                turn.prompt, turn.engine, turn.answer, turn.result
            );
        }
        println!("status: {}", app.status);
        assert!(
            app.status.contains("passes after the agent"),
            "{}",
            app.status
        );
        assert!(fs::read_to_string(root.join("calc.py"))?.contains("100"));
        Ok(())
    }
}
