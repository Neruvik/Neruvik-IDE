//! The background tasks in the Zadania side panel: a list to paste, how many run at
//! once, and a card per task with its state, questions and answers.

use crate::{
    caption, guard, pal, permission,
    tasks::{self, Action, Outcome, State, Task},
    workspace, App, Context, Frame, RichText, Stroke, Ui,
};

impl App {
    /// The background section: the form, the queue notice and the cards.
    pub(crate) fn background_tasks(&mut self, ui: &mut Ui, ctx: &Context) {
        let running = self.tasks.running();
        let title = if running > 0 {
            t!("tasks_panel.title.running", n = running)
        } else {
            t!("tasks_panel.title.total", n = self.tasks.tasks.len())
        };
        let mut clicks = Vec::new();
        egui::CollapsingHeader::new(RichText::new(title).size(11.0).strong().color(pal().muted))
            .id_salt("background-tasks")
            .default_open(true)
            .show(ui, |ui| {
                self.paste_form(ui);
                if let Some(notice) = &self.tasks.notice {
                    ui.label(RichText::new(notice).color(pal().amber).size(11.5));
                }
                if self.tasks.tasks.iter().any(|task| task.state.finished())
                    && ui.small_button(t!("tasks_panel.clear_finished")).clicked()
                {
                    clicks.extend(
                        self.tasks
                            .tasks
                            .iter()
                            .filter(|task| task.state.finished())
                            .map(|task| (task.id, Action::Remove)),
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt("background-cards")
                    .max_height(ui.ctx().screen_rect().height() * 0.45)
                    .show(ui, |ui| {
                        for task in &mut self.tasks.tasks {
                            if let Some(action) = card(ui, task) {
                                clicks.push((task.id, action));
                            }
                            ui.add_space(6.0);
                        }
                    });
            });
        for (id, action) in clicks {
            self.task_action(id, action, ctx);
        }
    }

    /// The list to paste, where new tasks' work goes, and how many run at once.
    fn paste_form(&mut self, ui: &mut Ui) {
        ui.add(
            egui::TextEdit::multiline(&mut self.tasks.paste)
                .hint_text(t!("tasks_panel.paste.hint"))
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        let lines = tasks::parse_list(&self.tasks.paste);
        let mut add = false;
        let mut limit = None;
        ui.horizontal_wrapped(|ui| {
            outcome_choice(ui, &mut self.tasks.outcome);
            let current = self
                .workspace
                .as_ref()
                .map_or(0, |workspace| workspace.settings.tasks_parallel);
            let mut value = if current == 0 {
                tasks::DEFAULT_PARALLEL
            } else {
                current
            };
            let response = ui
                .add(
                    egui::DragValue::new(&mut value)
                        .range(1..=tasks::MAX_PARALLEL)
                        .suffix(t!("tasks_panel.parallel.suffix")),
                )
                .on_hover_text(t!("tasks_panel.parallel.tooltip"));
            if response.changed() {
                limit = Some(value);
            }
            add = ui
                .add_enabled(
                    !lines.is_empty(),
                    crate::theme::primary(egui::Button::new(t!(
                        "tasks_panel.queue",
                        n = lines.len()
                    ))),
                )
                .clicked();
        });
        if let Some(limit) = limit {
            self.set_tasks_parallel(limit);
        }
        if add {
            self.tasks.paste.clear();
            let tasks = lines
                .into_iter()
                .map(|line| {
                    let request = tasks::request(&line);
                    (line, request, None)
                })
                .collect();
            self.queue_tasks(tasks);
        }
    }

    fn set_tasks_parallel(&mut self, limit: usize) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        workspace.settings.tasks_parallel = limit;
        let path = workspace.root().join(".neruvik/config.json");
        if let Err(error) = workspace::write_json(&path, &workspace.settings) {
            self.status = t!("tasks_panel.status.settings_save_failed", error = error).into_owned();
        }
    }
}

fn outcome_choice(ui: &mut Ui, outcome: &mut Outcome) {
    ui.selectable_value(outcome, Outcome::Merge, t!("tasks_panel.outcome.merge"))
        .on_hover_text(t!("tasks_panel.outcome.merge.tooltip"));
    ui.selectable_value(outcome, Outcome::PullRequest, t!("tasks_panel.outcome.pr"))
        .on_hover_text(t!("tasks_panel.outcome.pr.tooltip"));
}

/// What the task is doing, in words, and its color.
fn state_label(task: &Task) -> (String, egui::Color32) {
    let state = |key: &str| t!(format!("tasks_panel.state.{key}")).into_owned();
    match &task.state {
        State::Queued => (state("queued"), pal().muted),
        State::Preparing => (state("preparing"), pal().muted),
        State::Working if task.ask.is_some() => (state("asking"), pal().amber),
        State::Working => (state("working"), pal().accent),
        State::Committing => (state("committing"), pal().muted),
        State::Review if task.reviewed => (state("reviewed"), pal().green),
        State::Review => (state("review"), pal().amber),
        State::Delivering => match task.outcome {
            Outcome::Merge => (state("merging"), pal().muted),
            Outcome::PullRequest => (state("pushing"), pal().muted),
        },
        State::Discarding => (state("discarding"), pal().muted),
        State::Conflicts(files) if files.is_empty() => (state("conflicts_done"), pal().green),
        State::Conflicts(files) => (
            crate::i18n::plural("tasks_panel.state.conflicts", files.len()),
            pal().amber,
        ),
        State::Merged => (state("merged"), pal().green),
        State::Proposed(_) => (state("proposed"), pal().green),
        State::Failed(reason) => (reason.clone(), pal().error),
        State::Stopped => (state("stopped"), pal().muted),
    }
}

/// The line under the title: the state, then the branch and the cost when there are any.
fn status_line(task: &Task) -> (String, egui::Color32) {
    let (mut line, color) = state_label(task);
    if let Some(place) = &task.place {
        line.push_str(&format!(" · {}", place.branch));
    }
    if task.cost > 0.0 {
        line.push_str(&format!(" · {}", crate::usage::dollars(task.cost)));
    }
    (line, color)
}

/// One task: its state, the agent's question, what went wrong, and the actions.
fn card(ui: &mut Ui, task: &mut Task) -> Option<Action> {
    let mut action = None;
    Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                if task.state.running() {
                    ui.spinner();
                }
                ui.add(egui::Label::new(RichText::new(&task.title).strong().size(12.5)).wrap());
            });
            let (line, color) = status_line(task);
            ui.add(egui::Label::new(RichText::new(line).color(color).size(11.5)).wrap());
            if task.state == State::Working {
                if let Some(step) = task.last_step() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(step)
                                .monospace()
                                .size(11.0)
                                .color(pal().muted),
                        )
                        .truncate(),
                    );
                }
            }
            if let Some(ask) = &task.ask {
                ui.add_space(4.0);
                action = permission::view(ui, ask, 120.0).map(Action::Answer);
            }
            if let Some(error) = &task.error {
                ui.add(egui::Label::new(RichText::new(error).color(pal().amber).size(11.5)).wrap());
            }
            details(ui, task);
            ui.add_space(4.0);
            if let Some(clicked) = buttons(ui, task) {
                action = Some(clicked);
            }
        });
    action
}

/// The guard's findings and the agent's answer, folded.
fn details(ui: &mut Ui, task: &Task) {
    if !task.findings.is_empty() && !task.state.running() {
        egui::CollapsingHeader::new(
            RichText::new(t!("tasks_panel.findings", n = task.findings.len()))
                .color(pal().amber)
                .size(11.5),
        )
        .id_salt(("task-findings", task.id))
        .show(ui, |ui| guard::list(ui, &task.findings));
    }
    if !task.answer.is_empty() && !task.state.running() {
        egui::CollapsingHeader::new(RichText::new(t!("tasks_panel.answer")).size(11.5))
            .id_salt(("task-answer", task.id))
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&task.answer).size(12.0)).wrap());
            });
    }
    if let State::Proposed(address) = &task.state {
        if address.contains("://") {
            ui.hyperlink(address);
        }
    }
}

/// The actions that fit the task's state.
fn buttons(ui: &mut Ui, task: &mut Task) -> Option<Action> {
    let mut action = None;
    let has_place = task.place.is_some();
    let target = task.place.as_ref().map(|place| place.target.clone());
    let confirm_id = egui::Id::new(("task-discard", task.id));
    let confirming = ui.data(|data| data.get_temp::<bool>(confirm_id).unwrap_or(false));
    ui.horizontal_wrapped(|ui| match &task.state {
        State::Queued => {
            if ui.small_button(t!("tasks_panel.pause")).clicked() {
                action = Some(Action::Stop);
            }
        }
        State::Working => {
            if ui.small_button(t!("common.stop")).clicked() {
                action = Some(Action::Stop);
            }
        }
        State::Review => {
            if ui.small_button(t!("tasks_panel.show_changes")).clicked() {
                action = Some(Action::Review);
            }
            let deliver = match task.outcome {
                Outcome::Merge => target.as_ref().map_or_else(
                    || t!("tasks_panel.deliver.merge_to_branch"),
                    |target| t!("tasks_panel.deliver.merge_to", target = target),
                ),
                Outcome::PullRequest if task.findings.is_empty() => t!("tasks_panel.deliver.pr"),
                Outcome::PullRequest => t!("tasks_panel.deliver.pr_anyway"),
            };
            if ui
                .add_enabled(
                    task.reviewed,
                    crate::theme::primary(egui::Button::new(deliver)),
                )
                .on_disabled_hover_text(t!("tasks_panel.deliver.review_first.tooltip"))
                .clicked()
            {
                action = Some(Action::Deliver);
            }
        }
        State::Stopped | State::Failed(_) if has_place => {
            if ui.small_button(t!("tasks_panel.show_changes")).clicked() {
                action = Some(Action::Review);
            }
        }
        State::Stopped | State::Failed(_) => {
            if ui.small_button(t!("tasks_panel.retry")).clicked() {
                action = Some(Action::Retry);
            }
            if ui.small_button(t!("tasks_panel.remove")).clicked() {
                action = Some(Action::Remove);
            }
        }
        State::Conflicts(files) => {
            ui.vertical(|ui| {
                for (index, file) in files.iter().enumerate() {
                    if ui
                        .link(RichText::new(format!("⚠ {file}")).color(pal().amber))
                        .on_hover_text(t!("tasks_panel.resolve.tooltip"))
                        .clicked()
                    {
                        action = Some(Action::Resolve(index));
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .add(crate::theme::primary(egui::Button::new(t!(
                            "tasks_panel.finish_merge"
                        ))))
                        .on_hover_text(t!("tasks_panel.finish_merge.tooltip"))
                        .clicked()
                    {
                        action = Some(Action::ContinueMerge);
                    }
                    if ui
                        .small_button(t!("tasks_panel.abort_merge"))
                        .on_hover_text(t!("tasks_panel.abort_merge.tooltip"))
                        .clicked()
                    {
                        action = Some(Action::AbortMerge);
                    }
                });
            });
        }
        State::Merged | State::Proposed(_) => {
            if ui
                .small_button(t!("tasks_panel.remove_from_list"))
                .clicked()
            {
                action = Some(Action::Remove);
            }
        }
        State::Preparing | State::Committing | State::Delivering | State::Discarding => {}
    });
    if has_place && !task.state.running() && !matches!(task.state, State::Conflicts(_)) {
        if let Some(clicked) = rework(ui, task, confirm_id, confirming) {
            action = Some(clicked);
        }
    }
    action
}

/// Where the work goes, a follow-up for the agent, and taking the work away.
fn rework(ui: &mut Ui, task: &mut Task, confirm_id: egui::Id, confirming: bool) -> Option<Action> {
    let mut action = None;
    let mut outcome = task.outcome;
    ui.horizontal(|ui| {
        caption(ui, &t!("tasks_panel.outcome.caption"));
        outcome_choice(ui, &mut outcome);
    });
    if outcome != task.outcome {
        action = Some(Action::Outcome(outcome));
    }
    ui.horizontal(|ui| {
        let input = ui.add(
            egui::TextEdit::singleline(&mut task.follow_up)
                .hint_text(t!("tasks_panel.follow_up.hint"))
                .desired_width(ui.available_width() - 70.0),
        );
        let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if (ui
            .add_enabled(
                !task.follow_up.trim().is_empty(),
                egui::Button::new(t!("tasks_panel.follow_up.send")).small(),
            )
            .clicked()
            || enter)
            && !task.follow_up.trim().is_empty()
        {
            action = Some(Action::FollowUp);
        }
    });
    ui.horizontal(|ui| {
        if confirming {
            ui.label(RichText::new(t!("tasks_panel.discard.confirm")).size(11.5));
            if ui
                .small_button(RichText::new(t!("tasks_panel.discard.yes")).color(pal().error))
                .clicked()
            {
                action = Some(Action::Discard);
                ui.data_mut(|data| data.remove::<bool>(confirm_id));
            }
            if ui.small_button(t!("tasks_panel.discard.no")).clicked() {
                ui.data_mut(|data| data.remove::<bool>(confirm_id));
            }
        } else if ui.small_button(t!("tasks_panel.discard.start")).clicked() {
            ui.data_mut(|data| data.insert_temp(confirm_id, true));
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::Place;

    fn task(state: State) -> Task {
        let mut task = Task::default();
        task.title = "Fix the parser".into();
        task.state = state;
        task
    }

    #[test]
    fn review_turns_green_once_the_changes_were_seen() {
        let mut review = task(State::Review);
        assert_eq!(state_label(&review).1, pal().amber);
        review.reviewed = true;
        assert_eq!(state_label(&review).1, pal().green);
    }

    #[test]
    fn a_failure_shows_its_reason_in_the_error_color() {
        let failed = task(State::Failed("the build broke".into()));
        assert_eq!(
            state_label(&failed),
            ("the build broke".into(), pal().error)
        );
    }

    #[test]
    fn resolved_conflicts_read_as_done() {
        let done = task(State::Conflicts(Vec::new()));
        let open = task(State::Conflicts(vec!["src/lib.rs".into()]));
        assert_eq!(state_label(&done).1, pal().green);
        assert_eq!(state_label(&open).1, pal().amber);
        assert_ne!(state_label(&done).0, state_label(&open).0);
    }

    #[test]
    fn delivering_names_where_the_work_goes() {
        let mut merging = task(State::Delivering);
        merging.outcome = Outcome::Merge;
        let mut pushing = task(State::Delivering);
        pushing.outcome = Outcome::PullRequest;
        assert_ne!(state_label(&merging).0, state_label(&pushing).0);
    }

    #[test]
    fn status_line_adds_the_branch_and_the_cost() {
        let mut failed = task(State::Failed("stopped early".into()));
        assert_eq!(status_line(&failed).0, "stopped early");
        failed.place = Some(Place {
            slug: "fix-parser".into(),
            branch: "neruvik/fix-parser".into(),
            target: "main".into(),
        });
        assert_eq!(status_line(&failed).0, "stopped early · neruvik/fix-parser");
        failed.cost = 0.5;
        assert_eq!(
            status_line(&failed).0,
            format!(
                "stopped early · neruvik/fix-parser · {}",
                crate::usage::dollars(0.5)
            )
        );
    }
}
