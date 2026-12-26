//! The fix loop: the agent repairs a failing run configuration, which then runs again.

use super::{
    Access, App, Context, Dock, Purpose, RichText, RunConfig, Stream, Ui, fix_prompt, fixes, pal,
    runs, specs,
};

pub const ATTEMPTS: usize = 3;

pub struct FixLoop {
    pub config: RunConfig,
    pub attempt: usize,
    pub running: bool,
    pub task: Option<specs::TaskRef>,
}

impl App {
    pub(super) fn launch_for_fix(&mut self, config: &RunConfig, ctx: &Context) {
        if self.execution.active.is_some() {
            self.status = t!("agent.stop_run_first").into_owned();
            self.fix = None;
            return;
        }
        let variables = self.variables();
        let Some(workspace) = &self.workspace else {
            return;
        };
        match runs::launch(&self.launcher(workspace), config, &variables, ctx) {
            Ok(job) => {
                self.execution.start(Stream::Output, job, &config.name);
                self.panels.show(Dock::Process(Stream::Output));
            }
            Err(error) => {
                self.status = format!("{}: {error}", config.name);
                self.fix = None;
            }
        }
    }

    pub(super) fn start_fix_loop(
        &mut self,
        config: &RunConfig,
        task: Option<specs::TaskRef>,
        run_first: bool,
        ctx: &Context,
    ) {
        self.views.failed_run = None;
        self.fix = Some(FixLoop {
            config: config.clone(),
            attempt: 0,
            running: run_first,
            task,
        });
        if run_first {
            self.launch_for_fix(config, ctx);
        } else {
            self.request_fix(ctx);
        }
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
        let request = fix_prompt(
            &fix.config,
            self.execution.log(Stream::Output),
            task.as_deref(),
        );
        if !self.start_agent(label, request, Access::Edit, Purpose::Fix, ctx) {
            self.fix = None;
        }
    }

    pub(crate) fn run_finished(&mut self, result: &crate::workspace::JobResult, ctx: &Context) {
        use crate::workspace::JobResult;
        if let JobResult::NotStarted(message) | JobResult::TargetFailed(message) = result {
            // There is nothing in the project for the agent to repair, and a program that may
            // still run in its target is not started again.
            self.fix = None;
            self.views.failed_run = None;
            self.status.clone_from(message);
            return;
        }
        let success = result.success();
        let Some(fix) = self.fix.as_ref().filter(|fix| fix.running) else {
            let current = self
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.runs.get(self.task))
                .map(|config| config.name.clone());
            self.views.failed_run = current.filter(|_| !success);
            return;
        };
        let name = fix.config.name.clone();
        let attempts = fix.attempt;
        if success {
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
            self.views.failed_run = Some(name.clone());
            self.status = t!("agent.fix.gave_up", name = name, max = ATTEMPTS).into_owned();
        } else {
            self.request_fix(ctx);
        }
    }

    pub(crate) fn fix_current_run(&mut self, run_first: bool, ctx: &Context) {
        let Some(config) = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.runs.get(self.task).cloned())
        else {
            self.status = t!("agent.fix.no_config").into_owned();
            return;
        };
        self.start_fix_loop(&config, None, run_first, ctx);
    }

    pub(crate) fn fix_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut stop = false;
        let mut start = false;
        if let Some(fix) = &self.fix {
            ui.horizontal(|ui| {
                ui.spinner();
                let text = if fix.running {
                    t!("agent.fix.running", name = fix.config.name).into_owned()
                } else {
                    t!("agent.fix.fixing", attempt = fix.attempt, max = ATTEMPTS).into_owned()
                };
                ui.label(RichText::new(text).color(pal().accent));
                stop = ui.button(t!("agent.fix.stop")).clicked();
            });
        } else if let Some(name) = &self.views.failed_run {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("agent.fix.run_failed", name = name)).color(pal().amber));
                start = ui
                    .add_enabled(
                        self.agent_job.is_none(),
                        egui::Button::new(t!("agent.fix.button")),
                    )
                    .on_hover_text(t!("agent.fix.button.tooltip"))
                    .clicked();
            });
        }
        if stop {
            self.fix = None;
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
            self.execution.stop();
        }
        if start {
            self.fix_current_run(false, ctx);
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
        app.fix_current_run(true, &ctx);
        let deadline = Instant::now() + Duration::from_secs(300);
        while (app.fix.is_some() || app.agent_job.is_some() || app.execution.active.is_some())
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
