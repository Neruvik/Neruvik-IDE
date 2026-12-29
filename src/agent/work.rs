//! Work in the Execute mode: the snapshot before it, and the review and undo after it.

use super::{
    Access, App, Context, Followup, Frame, Path, PendingStart, Purpose, RichText, Stroke, Ui, Work,
    WorkJob, execute_prompt, git, guard, hunks, pal, tools,
};
use crate::button::ActionButton;
use crate::message::Message;

enum WorkAction {
    Keep,
    Diff,
    Review,
    Undo,
}

/// The files the agent changed, what the guard found in them, and what to do next.
fn work_summary(ui: &mut Ui, work: &Work) -> Option<WorkAction> {
    if let Some(error) = &work.error {
        Message::error(error).show(ui);
    }
    if work.changes.is_empty() {
        ui.label(RichText::new(t!("agent.work.no_changes")).color(pal().muted));
        return ui
            .add(ActionButton::secondary("OK").row())
            .clicked()
            .then_some(WorkAction::Keep);
    }
    ui.label(RichText::new(crate::i18n::plural("agent.work.title", work.changes.len())).strong());
    for change in work.changes.iter().take(12) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(change.mark.to_string())
                    .monospace()
                    .color(git::mark_color(change.mark)),
            );
            ui.label(RichText::new(change.path.display().to_string()).monospace());
        });
    }
    if work.changes.len() > 12 {
        ui.label(
            RichText::new(t!("agent.work.more", n = work.changes.len() - 12)).color(pal().muted),
        );
    }
    if !work.findings.is_empty() {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(
            RichText::new(t!("agent.work.guard", n = work.findings.len())).color(pal().amber),
        )
        .id_salt("work-guard")
        .default_open(true)
        .show(ui, |ui| guard::list(ui, &work.findings));
    }
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if !work.hunks.is_empty()
            && ui
                .button(t!("agent.work.review_hunks", n = work.hunks.len()))
                .on_hover_text(t!("agent.work.review_hunks.tooltip"))
                .clicked()
        {
            action = Some(WorkAction::Review);
        }
        if ui
            .add(ActionButton::secondary(t!("agent.work.show_diff")).row())
            .clicked()
        {
            action = Some(WorkAction::Diff);
        }
        if ui
            .button(RichText::new(t!("agent.work.keep")).color(pal().green))
            .on_hover_text(t!("agent.work.keep.tooltip"))
            .clicked()
        {
            action = Some(WorkAction::Keep);
        }
        if ui
            .button(RichText::new(t!("agent.work.undo_all")).color(pal().error))
            .on_hover_text(t!("agent.work.undo_all.tooltip"))
            .clicked()
        {
            action = Some(WorkAction::Undo);
        }
    });
    action
}

impl App {
    /// Start the Execute mode: snapshot the project on a worker thread, then let the agent
    /// edit and build. `then` runs when the start ends; when it cannot even begin, it comes
    /// back in the error.
    pub(crate) fn start_work(
        &mut self,
        label: String,
        request: &str,
        then: Followup,
        ctx: &Context,
    ) -> Result<(), Followup> {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return Err(then);
        };
        if let Some(tab) = self.tabs.iter().find(|tab| tab.dirty()) {
            self.status = t!("agent.save_first", file = tab.relative.display()).into_owned();
            return Err(then);
        }
        if self.work_job.is_some() {
            self.status = t!("agent.git_busy").into_owned();
            return Err(then);
        }
        if self.agent_job.is_some() {
            self.status = t!("agent.busy").into_owned();
            return Err(then);
        }
        if self
            .work
            .as_ref()
            .is_some_and(|work| !work.changes.is_empty())
        {
            self.status = t!("agent.keep_or_undo_first").into_owned();
            return Err(then);
        }
        let start = Box::new(PendingStart {
            label,
            request: request.to_owned(),
            images: std::mem::take(&mut self.outgoing_images),
            root: root.clone(),
            then,
        });
        // `work_job` was checked above, so the job always starts.
        self.spawn_work_job(ctx, move || WorkJob::Snapshot {
            result: git::snapshot(&root),
            start,
        });
        Ok(())
    }

    /// The snapshot is in: start the agent, or report why it cannot.
    fn finish_snapshot(
        &mut self,
        result: Result<String, String>,
        start: PendingStart,
        ctx: &Context,
    ) {
        let PendingStart {
            label,
            request,
            images,
            root,
            then,
        } = start;
        let same_project = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.root() == root);
        let started = same_project
            && match result {
                Ok(before) => {
                    self.work = None;
                    self.work_before = Some(before);
                    self.outgoing_images = images;
                    let started = self.start_agent(
                        label,
                        execute_prompt(&request),
                        Access::Execute,
                        Purpose::Execute,
                        ctx,
                    );
                    self.outgoing_images.clear();
                    if !started {
                        self.work_before = None;
                    }
                    started
                }
                Err(error) => {
                    self.status = t!("agent.needs_git", error = error).into_owned();
                    false
                }
            };
        match then {
            Followup::Prompt(item) if started => {
                if let Some(turn) = self.agent_turns.last_mut() {
                    turn.attachment = item.attachment.map(|attachment| attachment.path);
                }
            }
            Followup::Prompt(item) => self.restore_composer(*item),
            Followup::FailedCommand if started => self.views.failed_command = None,
            Followup::ShowAgent if started => self.panels.show(crate::tool_windows::Panel::Agent),
            Followup::Conflict if started => self.conflict = None,
            Followup::FailedCommand | Followup::ShowAgent | Followup::Conflict => {}
        }
    }

    /// Compare the project with the snapshot taken before the agent started, on a worker
    /// thread; `poll_work_job` stores the result.
    pub(crate) fn review_work(&mut self, ctx: &Context, annotate: bool) {
        let (Some(before), Some(root)) = (
            self.work_before.take(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        let kept = before.clone();
        let started = self.spawn_work_job(ctx, move || {
            let result = git::snapshot(&root).and_then(|after| {
                Ok((
                    git::snapshot_changes(&root, &before, &after)?,
                    git::snapshot_patch(&root, &before, &after)?,
                ))
            });
            WorkJob::Review {
                before,
                result,
                annotate,
            }
        });
        if !started {
            self.work_before = Some(kept);
        }
    }

    /// Store the review of an Execute run once its git step is done.
    fn finish_review(
        &mut self,
        before: String,
        result: Result<(Vec<git::Change>, String), String>,
        annotate: bool,
        ctx: &Context,
    ) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (changes, patch, error) = match result {
            Ok((changes, patch)) => (changes, patch, None),
            Err(error) => (Vec::new(), String::new(), Some(error)),
        };
        self.reload_clean_tabs(&root, &changes);
        self.git.wanted = true;
        self.make = None;
        self.http.collection = None;
        self.work = Some(Work {
            before,
            changes,
            error,
            hunks: hunks::parse(&patch),
            findings: guard::scan(&patch),
        });
        if annotate {
            self.note_work(ctx);
        }
    }

    pub(crate) fn reload_clean_tabs(&mut self, root: &Path, changes: &[git::Change]) {
        for tab in &mut self.tabs {
            if tab.dirty() || !changes.iter().any(|change| change.path == tab.relative) {
                continue;
            }
            let _ = tab.reload(&root.join(&tab.relative));
        }
    }

    /// Run a slow git step off the UI thread. Only one runs at a time, so two clicks never overlap.
    pub(crate) fn spawn_work_job(
        &mut self,
        ctx: &Context,
        job: impl FnOnce() -> WorkJob + Send + 'static,
    ) -> bool {
        if self.work_job.is_some() {
            self.status = t!("agent.git_busy").into_owned();
            return false;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(job());
            ctx.request_repaint();
        });
        self.work_job = Some(receiver);
        true
    }

    /// Apply the result of the git step started by `spawn_work_job`.
    pub(crate) fn poll_work_job(&mut self, ctx: &Context) {
        use std::sync::mpsc::TryRecvError;
        let Some(received) = self
            .work_job
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv)
        else {
            return;
        };
        let reply = match received {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.work_job = None;
                return;
            }
        };
        self.work_job = None;
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        match reply {
            WorkJob::Snapshot { result, start } => self.finish_snapshot(result, *start, ctx),
            WorkJob::Diff(Ok(diff)) => {
                self.set_diff(diff);
                self.show_tool(tools::Tool::Diff);
            }
            WorkJob::Diff(Err(error)) => self.status = error,
            WorkJob::Undo { work, result } => match (result, root) {
                (Ok(()), Some(root)) => {
                    self.status = crate::i18n::plural("agent.undone", work.changes.len());
                    self.reload_clean_tabs(&root, &work.changes);
                    self.git.wanted = true;
                }
                (Err(error), _) => {
                    self.status = t!("agent.undo_failed", error = error).into_owned();
                    self.work = Some(work);
                }
                (Ok(()), None) => {}
            },
            WorkJob::Hunk {
                index,
                hunk,
                result,
            } => self.finish_revert_hunk(index, hunk, result, root.as_deref()),
            WorkJob::Review {
                before,
                result,
                annotate,
            } => self.finish_review(before, result, annotate, ctx),
        }
    }

    fn show_work_diff(&mut self, ctx: &Context) {
        let (Some(work), Some(root)) = (
            &self.work,
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        let before = work.before.clone();
        self.spawn_work_job(ctx, move || {
            WorkJob::Diff(
                git::snapshot(&root).and_then(|after| git::snapshot_diff(&root, &before, &after)),
            )
        });
    }

    fn undo_work(&mut self, ctx: &Context) {
        if self.work_job.is_some() {
            self.status = t!("agent.git_busy").into_owned();
            return;
        }
        let (Some(work), Some(root)) = (
            self.work.take(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.dirty() && work.changes.iter().any(|c| c.path == tab.relative))
        {
            self.status =
                t!("agent.unsaved_before_undo", file = tab.relative.display()).into_owned();
            self.work = Some(work);
            return;
        }
        self.spawn_work_job(ctx, move || {
            let result = git::restore_snapshot(&root, &work.before, &work.changes);
            WorkJob::Undo { work, result }
        });
    }

    pub(crate) fn work_card(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        let Some(work) = &self.work else {
            return;
        };
        let mut action = None;
        Frame::new()
            .fill(pal().card)
            .corner_radius(10.0)
            .stroke(Stroke::new(1.0_f32, pal().accent))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                action = work_summary(ui, work);
            });
        ui.add_space(10.0);
        match action {
            Some(WorkAction::Keep) => self.work = None,
            Some(WorkAction::Diff) => self.show_work_diff(ctx),
            Some(WorkAction::Review) => self.show_tool(tools::Tool::Hunks),
            Some(WorkAction::Undo) => self.undo_work(ctx),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{Mode, PathBuf};
    use std::fs;
    use std::io;
    use std::time::{Duration, Instant};

    #[test]
    fn the_snapshot_is_taken_off_the_ui_thread_and_a_failure_returns_the_message() -> io::Result<()>
    {
        // Not a git repository, so the snapshot fails.
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        app.agent_mode = Mode::Execute;
        app.prompt = "Change something".into();
        app.send_agent(&ctx);
        // `send_agent` came back with the snapshot still running: nothing waited for it.
        assert!(app.work_job.is_some());
        assert_eq!(app.prompt, "");
        assert!(app.agent_turns.is_empty());
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.work_job.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            app.poll_work_job(&ctx);
        }
        assert!(app.work_job.is_none());
        assert_eq!(app.prompt, "Change something");
        assert!(app.agent_turns.is_empty());
        assert!(app.work_before.is_none());
        assert_ne!(app.status, "");
        Ok(())
    }

    #[test]
    fn a_message_sent_while_the_snapshot_runs_waits_in_the_queue() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        app.agent_mode = Mode::Execute;
        app.prompt = "First".into();
        app.send_agent(&ctx);
        app.agent_mode = Mode::Ask;
        app.prompt = "Second".into();
        app.send_agent(&ctx);
        assert_eq!(app.agent_queue.len(), 1);
        assert!(app.agent_turns.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta (claude lub codex)"]
    fn execute_mode_edits_builds_resumes_and_undoes_with_the_installed_agent() -> io::Result<()> {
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
        fs::write(root.join("Makefile"), "test:\n\tpython3 -m unittest -q\n")?;
        fs::write(root.join(".gitignore"), "__pycache__/\n")?;
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=K", "-c", "user.email=k@example.invalid"])
                .args(args)
                .current_dir(root)
                .output()
                .map(drop)
        };
        git(&["init", "-q"])?;
        git(&["add", "."])?;
        git(&["commit", "-q", "-m", "init"])?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(300);
            while (app.agent_job.is_some() || app.work_job.is_some()) && Instant::now() < deadline {
                app.poll(&ctx);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        app.agent_mode = Mode::Execute;
        app.prompt =
            "Test w test_calc.py nie przechodzi. Popraw calc.py i sprawdź poleceniem make test."
                .into();
        app.send_agent(&ctx);
        wait(&mut app);
        // The hunk notes run as a turn of their own after the work.
        let turn = app
            .agent_turns
            .iter()
            .rev()
            .find(|turn| turn.purpose == Purpose::Execute)
            .unwrap();
        println!("{:?}\n{}\n{:?}", turn.steps, turn.answer, turn.result);
        assert!(turn.thread.is_some());
        assert!(turn.steps.iter().any(|step| step.contains("calc.py")));
        assert!(turn.steps.iter().any(|step| step.contains("make test")));
        assert!(!turn.answer.contains("odrzu"), "{}", turn.answer);
        let work = app.work.as_ref().expect("work to review");
        assert_eq!(
            work.changes
                .iter()
                .map(|c| c.path.clone())
                .collect::<Vec<_>>(),
            [PathBuf::from("calc.py")]
        );
        assert!(fs::read_to_string(root.join("calc.py"))?.contains("100"));

        app.agent_mode = Mode::Ask;
        app.prompt = "Który plik przed chwilą zmieniłeś? Odpowiedz samą nazwą pliku.".into();
        app.send_agent(&ctx);
        wait(&mut app);
        let first = app.agent_turns[0].thread.clone();
        let turn = app.agent_turns.last().unwrap();
        println!("{}\n{:?}", turn.answer, turn.result);
        assert!(turn.answer.contains("calc.py"), "{}", turn.answer);
        assert_eq!(turn.thread, first);

        app.undo_work(&ctx);
        while app.work_job.is_some() {
            std::thread::sleep(Duration::from_millis(20));
            app.poll_work_job(&ctx);
        }
        assert!(app.work.is_none());
        assert!(fs::read_to_string(root.join("calc.py"))?.contains("total - percent"));
        Ok(())
    }
}
