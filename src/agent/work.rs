//! Work in the Execute mode: the snapshot before it, and the review and undo after it.

use super::{
    Access, App, Context, Followup, Path, PendingStart, Purpose, RichText, Ui, Work, WorkJob,
    execute_prompt, git, guard, hunks, pal, tools,
};
use crate::button::{ActionButton, IconButton};
use crate::card::Card;
use crate::language;
use crate::list_row::ListRow;
use crate::message::Message;
use crate::section::SectionHeader;
use crate::theme::{row, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use egui::{Sense, vec2};

enum WorkAction {
    Keep,
    Diff,
    Review,
    Undo,
    Open(std::path::PathBuf),
}

/// The most files that the card lists.
const MOST_FILES: usize = 12;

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
    ui.spacing_mut().item_spacing.y = 0.0;
    work_title(ui, work);
    let mut action = None;
    for change in work.changes.iter().take(MOST_FILES) {
        if work_file(ui, change, &lines_of(&work.hunks, Some(&change.path))) {
            action = Some(WorkAction::Open(change.path.clone()));
        }
    }
    if work.changes.len() > MOST_FILES {
        let more = t!("agent.work.more", n = work.changes.len() - MOST_FILES);
        ui.label(RichText::new(more).color(pal().muted));
    }
    if !work.findings.is_empty() {
        ui.add_space(4.0);
        let header = SectionHeader::new(t!("agent.work.guard", n = work.findings.len()));
        header.fold(ui, "work-guard", true, |ui| guard::list(ui, &work.findings));
    }
    ui.add_space(6.0);
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0, pal().line);
    ui.add_space(8.0);
    action.or(work_actions(ui, work))
}

/// How many lines the hunks add and remove, in one file or in all.
fn lines_of(hunks: &[hunks::Hunk], path: Option<&Path>) -> String {
    let lines = hunks
        .iter()
        .filter(|hunk| path.is_none_or(|path| hunk.path == path))
        .flat_map(|hunk| &hunk.lines);
    let (mut added, mut removed) = (0, 0);
    for line in lines {
        added += usize::from(line.starts_with('+'));
        removed += usize::from(line.starts_with('-'));
    }
    match (added, removed) {
        (0, 0) => String::new(),
        (added, 0) => format!("+{added}"),
        (0, removed) => format!("−{removed}"),
        (added, removed) => format!("+{added} −{removed}"),
    }
}

fn work_title(ui: &mut Ui, work: &Work) {
    let title = crate::i18n::plural("agent.work.title", work.changes.len());
    ui.horizontal(|ui| {
        ui.set_height(row::DENSE);
        let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
        ui.label(egui::text::LayoutJob::single_section(title, format));
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(layout, |ui| {
            let lines = RichText::new(lines_of(&work.hunks, None)).size(text::SMALL);
            ui.label(lines.color(pal().muted));
        });
    });
}

/// A changed file; true when it was pressed, to open it.
fn work_file(ui: &mut Ui, change: &git::Change, lines: &str) -> bool {
    let path = change.path.display().to_string();
    let spoken = format!("{} {path}", change.mark);
    let (rect, response) = ListRow::new().height(row::DENSE).show(ui, &spoken);
    let y = rect.center().y;
    let format = |ink| egui::TextFormat::simple(egui::FontId::monospace(text::SMALL), ink);
    let mark = parts::text(
        ui,
        &change.mark.to_string(),
        format(git::mark_color(change.mark)),
        16.0,
    );
    parts::paint_text(ui, &mark, rect.left() + 8.0, y);
    let muted = text::weighted(text::SMALL, text::NORMAL, pal().muted);
    let lines = parts::text(ui, lines, muted, rect.width() / 3.0);
    let end = rect.right() - 8.0 - lines.size().x;
    parts::paint_text(ui, &lines, end, y);
    let left = rect.left() + 26.0;
    let path = parts::text(ui, &path, format(pal().ink), (end - left - 8.0).max(0.0));
    parts::paint_text(ui, &path, left, y);
    change.mark != 'D' && response.clicked()
}

/// To look through the changes is the main action; the others are beside it.
fn work_actions(ui: &mut Ui, work: &Work) -> Option<WorkAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        // Without hunks, such as for a picture, only the diff says what changed.
        let (label, hint, main) = if work.hunks.is_empty() {
            let hint = t!("agent.work.show_diff.tooltip");
            (t!("agent.work.show_diff"), hint, WorkAction::Diff)
        } else {
            let hint = t!("agent.work.review_hunks.tooltip");
            (t!("agent.work.review_hunks"), hint, WorkAction::Review)
        };
        let button = ActionButton::primary(label).icon(MenuIcon::Eye).toolbar();
        if ui.add(button).on_hover_text(hint).clicked() {
            action = Some(main);
        }
        let keep = ActionButton::secondary(t!("agent.work.keep")).toolbar();
        let keep = ui.add(keep).on_hover_text(t!("agent.work.keep.tooltip"));
        if keep.clicked() {
            action = Some(WorkAction::Keep);
        }
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(layout, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let undo = ActionButton::quiet(t!("agent.work.undo_all")).icon(MenuIcon::Undo);
            let undo = ui.add(undo.toolbar());
            if undo
                .on_hover_text(t!("agent.work.undo_all.tooltip"))
                .clicked()
            {
                action = Some(WorkAction::Undo);
            }
            if !work.hunks.is_empty() {
                let diff = IconButton::new(MenuIcon::FileDiff, t!("agent.work.show_diff"))
                    .hint(t!("agent.work.show_diff.tooltip"));
                if ui.add(diff).clicked() {
                    action = Some(WorkAction::Diff);
                }
            }
        });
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
        Card::new().dense().show(ui, |ui| {
            action = work_summary(ui, work);
        });
        ui.add_space(10.0);
        match action {
            Some(WorkAction::Keep) => self.work = None,
            Some(WorkAction::Diff) => self.show_work_diff(ctx),
            Some(WorkAction::Review) => self.show_tool(tools::Tool::Hunks),
            Some(WorkAction::Undo) => self.undo_work(ctx),
            Some(WorkAction::Open(path)) => {
                self.panels.maximized = false;
                self.open_at(&path, language::Position::default());
            }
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
        assert!(turn.steps.iter().any(|step| step.what.contains("calc.py")));
        assert!(
            turn.steps
                .iter()
                .any(|step| step.what.contains("make test"))
        );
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
