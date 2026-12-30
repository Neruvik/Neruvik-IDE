//! The background tasks in the Zadania side panel: a list to paste, how many run at
//! once, and a card per task with its state, questions and answers.

use crate::button::ActionButton;
use crate::card::Card;
use crate::link::Link;
use crate::message::Message;
use crate::number_field::NumberField;
use crate::radio::Radio;
use crate::section::SectionHeader;
use crate::segmented::{Choice, Segmented};
use crate::text_field::TextField;
use crate::theme::{control, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{
    App, Context, RichText, Ui, caption, guard, pal, permission,
    tasks::{self, Action, Outcome, State, Task},
    workspace,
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
        SectionHeader::new(title).fold(ui, "background-tasks", true, |ui| {
            self.paste_form(ui);
            if let Some(notice) = &self.tasks.notice {
                Message::warning(notice).show(ui);
            }
            if self.tasks.tasks.iter().any(|task| task.state.finished())
                && button(
                    ui,
                    &t!("tasks_panel.clear_finished"),
                    &t!("tasks_panel.clear_finished.tooltip"),
                )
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
                .max_height(ui.ctx().content_rect().height() * 0.45)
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
            TextField::new(&mut self.tasks.paste)
                .hint(t!("tasks_panel.paste.hint"))
                .rows(3),
        );
        let lines = tasks::parse_list(&self.tasks.paste);
        let mut limit = None;
        let title = t!("tasks_panel.outcome.title");
        let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
        ui.add_space(4.0);
        ui.label(egui::text::LayoutJob::single_section(
            title.to_string(),
            format,
        ));
        Radio::new(&*title)
            .option(
                Outcome::Merge,
                t!("tasks_panel.outcome.merge_long"),
                t!("tasks_panel.outcome.merge.tooltip"),
            )
            .option(
                Outcome::PullRequest,
                t!("tasks_panel.outcome.pr_long"),
                t!("tasks_panel.outcome.pr.tooltip"),
            )
            .show(ui, &mut self.tasks.outcome);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let current = self
                .workspace
                .as_ref()
                .map_or(0, |workspace| workspace.settings.tasks_parallel);
            let mut value = if current == 0 {
                tasks::DEFAULT_PARALLEL
            } else {
                current
            };
            let label = t!("tasks_panel.parallel.label");
            ui.label(RichText::new(&*label).size(text::BODY));
            let number = NumberField::new(&*label, 1..=tasks::MAX_PARALLEL, 1);
            if number.toolbar().show(ui, &mut value) {
                limit = Some(value);
            }
        })
        .response
        .on_hover_text(t!("tasks_panel.parallel.tooltip"));
        // On a row of its own: beside the options, a narrow panel breaks its label.
        let queue = ActionButton::primary(t!("tasks_panel.queue", n = lines.len()));
        let add = ui.add(queue.enabled(!lines.is_empty())).clicked();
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
    let options = [
        Choice::new(Outcome::Merge, t!("tasks_panel.outcome.merge"))
            .hint(t!("tasks_panel.outcome.merge.tooltip")),
        Choice::new(Outcome::PullRequest, t!("tasks_panel.outcome.pr"))
            .hint(t!("tasks_panel.outcome.pr.tooltip")),
    ];
    Segmented::new(t!("tasks_panel.outcome.caption"), options).show(ui, outcome);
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

/// What the state means for the person, where its name alone does not say what comes next.
fn state_hint(task: &Task) -> Option<String> {
    let hint = match &task.state {
        State::Queued => t!("tasks_panel.state.queued.tooltip"),
        State::Working if task.ask.is_some() => t!("tasks_panel.state.asking.tooltip"),
        State::Review if task.reviewed => t!("tasks_panel.state.reviewed.tooltip"),
        State::Review => t!("tasks_panel.state.review.tooltip"),
        State::Conflicts(files) if !files.is_empty() => {
            t!("tasks_panel.state.conflicts.tooltip")
        }
        State::Stopped if task.place.is_some() => t!("tasks_panel.state.stopped.tooltip"),
        State::Preparing
        | State::Working
        | State::Committing
        | State::Delivering
        | State::Discarding
        | State::Conflicts(_)
        | State::Merged
        | State::Proposed(_)
        | State::Failed(_)
        | State::Stopped => return None,
    };
    Some(hint.into_owned())
}

/// The branch and the cost, when there are any.
fn place_and_cost(task: &Task) -> Option<String> {
    let branch = task.place.as_ref().map(|place| place.branch.clone());
    let cost = (task.cost > 0.0).then(|| crate::usage::dollars(task.cost));
    let parts: Vec<_> = branch.into_iter().chain(cost).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// A small button that says what it does on hover.
fn button(ui: &mut Ui, label: &str, hint: &str) -> bool {
    ui.add(ActionButton::secondary(label).row())
        .on_hover_text(hint)
        .clicked()
}

/// One task: its state, the agent's question, what went wrong, and the actions.
fn card(ui: &mut Ui, task: &mut Task) -> Option<Action> {
    let mut action = None;
    Card::new().dense().show(ui, |ui| {
        ui.horizontal_top(|ui| {
            if task.state.running() {
                ui.spinner();
            }
            ui.add(egui::Label::new(RichText::new(&task.title).strong().size(text::SMALL)).wrap());
        });
        let (state, color) = state_label(task);
        let state = RichText::new(state).color(color).size(text::SMALL).strong();
        let label = ui.add(egui::Label::new(state).wrap());
        if let Some(hint) = state_hint(task) {
            label.on_hover_text(hint);
        }
        if let Some(line) = place_and_cost(task) {
            ui.add(
                egui::Label::new(RichText::new(line).color(pal().muted).size(text::CAPTION))
                    .truncate(),
            );
        }
        if task.state == State::Working
            && let Some(step) = task.last_step()
        {
            ui.add(
                egui::Label::new(
                    RichText::new(step)
                        .monospace()
                        .size(text::CAPTION)
                        .color(pal().muted),
                )
                .truncate(),
            );
        }
        if let Some(ask) = &mut task.ask {
            ui.add_space(4.0);
            action =
                permission::view(ui, ask, permission::Place::Worktree, None).map(Action::Answer);
        }
        if let Some(error) = &task.error {
            Message::error(error).show(ui);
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
        let header = SectionHeader::new(t!("tasks_panel.findings", n = task.findings.len()));
        header.fold(ui, ("task-findings", task.id), false, |ui| {
            guard::list(ui, &task.findings);
        });
    }
    if !task.answer.is_empty() && !task.state.running() {
        let header = SectionHeader::new(t!("tasks_panel.answer"));
        header.fold(ui, ("task-answer", task.id), false, |ui| {
            ui.add(egui::Label::new(RichText::new(&task.answer).size(text::SMALL)).wrap());
        });
    }
    if let State::Proposed(address) = &task.state
        && address.contains("://")
    {
        ui.add(Link::web(address, address));
    }
}

fn show_changes(ui: &mut Ui) -> bool {
    button(
        ui,
        &t!("tasks_panel.show_changes"),
        &t!("tasks_panel.show_changes.tooltip"),
    )
}

/// The actions that fit the task's state.
fn buttons(ui: &mut Ui, task: &mut Task) -> Option<Action> {
    let mut action = None;
    let has_place = task.place.is_some();
    let target = task.place.as_ref().map(|place| place.target.clone());
    let confirm_id = egui::Id::unique(("task-discard", task.id));
    let confirming = ui.data(|data| data.get_temp::<bool>(confirm_id).unwrap_or(false));
    ui.horizontal_wrapped(|ui| match &task.state {
        State::Queued => {
            if button(
                ui,
                &t!("tasks_panel.pause"),
                &t!("tasks_panel.pause.tooltip"),
            ) {
                action = Some(Action::Stop);
            }
        }
        State::Working => {
            if button(ui, &t!("common.stop"), &t!("tasks_panel.stop.tooltip")) {
                action = Some(Action::Stop);
            }
        }
        State::Review => {
            if show_changes(ui) {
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
                .add_enabled(task.reviewed, ActionButton::primary(deliver).row())
                .on_disabled_hover_text(t!("tasks_panel.deliver.review_first.tooltip"))
                .clicked()
            {
                action = Some(Action::Deliver);
            }
        }
        State::Stopped | State::Failed(_) if has_place => {
            if show_changes(ui) {
                action = Some(Action::Review);
            }
        }
        State::Stopped | State::Failed(_) => {
            if button(
                ui,
                &t!("tasks_panel.retry"),
                &t!("tasks_panel.retry.tooltip"),
            ) {
                action = Some(Action::Retry);
            }
            if button(
                ui,
                &t!("tasks_panel.remove"),
                &t!("tasks_panel.remove.tooltip"),
            ) {
                action = Some(Action::Remove);
            }
        }
        State::Conflicts(files) => {
            ui.vertical(|ui| {
                for (index, file) in files.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let icon = egui::Vec2::splat(control::ICON);
                        let (square, _) = ui.allocate_exact_size(icon, egui::Sense::hover());
                        menu_icons::paint(ui, square, MenuIcon::Warning, pal().amber);
                        if ui
                            .add(Link::new(file).code())
                            .on_hover_text(t!("tasks_panel.resolve.tooltip"))
                            .clicked()
                        {
                            action = Some(Action::Resolve(index));
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui
                        .add(ActionButton::primary(t!("tasks_panel.finish_merge")).row())
                        .on_hover_text(t!("tasks_panel.finish_merge.tooltip"))
                        .clicked()
                    {
                        action = Some(Action::ContinueMerge);
                    }
                    if ui
                        .add(ActionButton::secondary(t!("tasks_panel.abort_merge")).row())
                        .on_hover_text(t!("tasks_panel.abort_merge.tooltip"))
                        .clicked()
                    {
                        action = Some(Action::AbortMerge);
                    }
                });
            });
        }
        State::Merged | State::Proposed(_) => {
            if button(
                ui,
                &t!("tasks_panel.remove_from_list"),
                &t!("tasks_panel.remove_from_list.tooltip"),
            ) {
                action = Some(Action::Remove);
            }
        }
        State::Preparing | State::Committing | State::Delivering | State::Discarding => {}
    });
    if has_place
        && !task.state.running()
        && !matches!(task.state, State::Conflicts(_))
        && let Some(clicked) = rework(ui, task, confirm_id, confirming)
    {
        action = Some(clicked);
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
            TextField::new(&mut task.follow_up)
                .hint(t!("tasks_panel.follow_up.hint"))
                .width(ui.available_width() - 70.0),
        );
        let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if (ui
            .add_enabled(
                !task.follow_up.trim().is_empty(),
                ActionButton::secondary(t!("tasks_panel.follow_up.send")).row(),
            )
            .on_hover_text(t!("tasks_panel.follow_up.send.tooltip"))
            .on_disabled_hover_text(t!("tasks_panel.follow_up.empty.tooltip"))
            .clicked()
            || enter)
            && !task.follow_up.trim().is_empty()
        {
            action = Some(Action::FollowUp);
        }
    });
    ui.horizontal(|ui| {
        if confirming {
            ui.label(RichText::new(t!("tasks_panel.discard.confirm")).size(text::SMALL));
            if ui
                .add(ActionButton::danger(t!("tasks_panel.discard.yes")).row())
                .clicked()
            {
                action = Some(Action::Discard);
                ui.data_mut(|data| data.remove::<bool>(confirm_id));
            }
            if ui
                .add(ActionButton::secondary(t!("tasks_panel.discard.no")).row())
                .clicked()
            {
                ui.data_mut(|data| data.remove::<bool>(confirm_id));
            }
        } else if button(
            ui,
            &t!("tasks_panel.discard.start"),
            &t!("tasks_panel.discard.start.tooltip"),
        ) {
            ui.data_mut(|data| data.insert_temp(confirm_id, true));
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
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
    fn the_branch_and_the_cost_show_when_there_are_any() {
        let mut failed = task(State::Failed("stopped early".into()));
        assert_eq!(place_and_cost(&failed), None);
        failed.cost = 0.5;
        let cost = crate::usage::dollars(0.5);
        assert_eq!(place_and_cost(&failed).as_ref(), Some(&cost));
        failed.place = Some(Place {
            slug: "fix-parser".into(),
            branch: "neruvik/fix-parser".into(),
            target: "main".into(),
        });
        assert_eq!(
            place_and_cost(&failed),
            Some(format!("neruvik/fix-parser · {cost}"))
        );
    }

    #[test]
    fn states_that_wait_for_the_person_say_what_comes_next() {
        let mut review = task(State::Review);
        let unseen = state_hint(&review);
        assert!(unseen.is_some());
        review.reviewed = true;
        assert!(state_hint(&review).is_some_and(|hint| Some(hint) != unseen));
        assert!(state_hint(&task(State::Queued)).is_some());
        assert!(state_hint(&task(State::Conflicts(vec!["a.rs".into()]))).is_some());
        assert_eq!(state_hint(&task(State::Working)), None);
    }

    #[test]
    fn the_queue_button_keeps_its_label_on_one_line_in_a_narrow_panel() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None);
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            ui.set_max_width(210.0);
            app.paste_form(ui);
        });
        let label = t!("tasks_panel.queue", n = 0);
        let rows = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text.galley.rows.len()),
            _ => None,
        });
        assert_eq!(rows, Some(1));
    }

    #[test]
    fn a_button_explains_itself_on_hover() {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut queued = task(State::Queued);
        let mut place = egui::Rect::NOTHING;
        let mut texts = Vec::new();
        for frame in 0..6_u8 {
            let mut input = egui::RawInput {
                time: Some(f64::from(frame)),
                ..Default::default()
            };
            if frame == 1 {
                let at = egui::Event::PointerMoved(place.center());
                input.events.push(at);
            }
            let output = ctx.run_ui_quiet(input, |ui| {
                let _ = buttons(ui, &mut queued);
            });
            texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => {
                        Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .collect();
            if let Some((_, rect)) = texts
                .iter()
                .find(|(text, _)| *text == t!("tasks_panel.pause"))
            {
                place = *rect;
            }
        }
        let hint = t!("tasks_panel.pause.tooltip");
        assert!(texts.iter().any(|(text, _)| *text == hint), "{texts:?}");
    }
}
