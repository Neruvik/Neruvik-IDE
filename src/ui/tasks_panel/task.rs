//! The page of a background task: what the agent says, what it changed, what the guard found, and
//! where the work goes after the review.

use super::state::{self, minutes};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, SplitButton};
use crate::card::Card;
use crate::link::Link;
use crate::list_row::ListRow;
use crate::menu::Item;
use crate::message::Message;
use crate::preview::{Around, Place, Pressed};
use crate::radio::Radio;
use crate::review::Changed;
use crate::specs::TaskRef;
use crate::tasks::{Action, Outcome, State, Task};
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::{conversation, parts};
use crate::{App, Context, RichText, Ui, guard, language, pal, permission, usage};
use egui::{Align, Layout, Margin, Rect, Sense, UiBuilder, pos2, vec2};
use egui_commonmark::CommonMarkCache;

const HEADER: f32 = 72.0;
/// The room at the sides of the page.
const SIDE: f32 = 24.0;
/// The column at the right, and the page that has room for it.
const ASIDE: f32 = 284.0;
const WITH_ASIDE: f32 = 760.0;
const GAP: f32 = 16.0;

/// What was pressed on the page.
enum Click {
    Do(Action),
    /// Ask whether the work is to be thrown away.
    Discard,
    /// The plan that the task came from.
    Plan(TaskRef),
    Open(Place),
}

/// What the page is drawn with.
struct Scene<'a> {
    around: Around<'a>,
    cache: &'a mut CommonMarkCache,
    /// The title of the plan that the task came from.
    plan: Option<String>,
    click: Option<Click>,
}

impl App {
    pub(crate) fn task_page(&mut self, ui: &mut Ui, id: u64, ctx: &Context) {
        let plan = self
            .tasks
            .find(id)
            .and_then(|task| task.source.clone())
            .map(|source| {
                let _ = self.spec_text(&source.spec);
                self.specs.title_of(&source.spec)
            });
        let workspace = self.workspace.as_ref();
        let Some(task) = self.tasks.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        let mut scene = Scene {
            around: Around {
                syntax: &self.syntax,
                theme: &self.themes.themes["base16-ocean.dark"],
                root: workspace.map(crate::Workspace::root),
                files: workspace.map_or(&[], |workspace| &workspace.files),
                insert: false,
            },
            cache: &mut self.markdown,
            plan,
            click: None,
        };
        ui.push_id(("task-page", id), |ui| page(ui, task, &mut scene));
        match scene.click {
            Some(Click::Do(action)) => self.task_action(id, action, ctx),
            Some(Click::Discard) => self.tasks.discarding = Some(id),
            Some(Click::Plan(source)) => self.open_plan(&source.spec),
            Some(Click::Open(place)) => self.open_at(
                &place.file,
                language::Position {
                    line: place.line.saturating_sub(1),
                    character: place.column.saturating_sub(1),
                },
            ),
            None => {}
        }
    }
}

fn page(ui: &mut Ui, task: &mut Task, scene: &mut Scene<'_>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    header(ui, task, scene);
    let area = egui::ScrollArea::vertical().auto_shrink([false, false]);
    area.show(ui, |ui| {
        let margin = Margin {
            top: 4,
            bottom: 24,
            ..Margin::symmetric(24, 0)
        };
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = GAP;
            let whole = ui.available_rect_before_wrap();
            if whole.width() < WITH_ASIDE {
                main(ui, task, scene);
                aside(ui, task, scene);
                return;
            }
            let (left, right) = whole.split_left_right_at_x(whole.right() - ASIDE);
            let left = left.with_max_x(left.right() - GAP - 8.0);
            let mut used = 0.0_f32;
            for (rect, column) in [
                (left, main as fn(&mut Ui, &mut Task, &mut Scene<'_>)),
                (right, aside),
            ] {
                let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
                column(&mut inner, task, scene);
                used = used.max(inner.min_rect().height());
            }
            let size = vec2(whole.width(), used);
            ui.allocate_rect(Rect::from_min_size(whole.min, size), Sense::hover());
        });
    });
}

/// A title of the page with its buttons at the right. Gives the room of the line below the title.
pub(super) fn title_bar(
    ui: &mut Ui,
    title: impl FnOnce(&mut Ui),
    below: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) {
    let size = vec2(ui.available_width(), HEADER);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let inside = rect.shrink2(vec2(SIDE, 0.0));
    let builder = |rect, layout| UiBuilder::new().max_rect(rect).layout(layout);
    let right = Layout::right_to_left(Align::Center);
    let mut end = ui.new_child(builder(inside, right));
    end.spacing_mut().item_spacing.x = control::GAP;
    buttons(&mut end);
    let end = (end.min_rect().left() - 16.0).max(inside.left());
    let line = |top: f32| {
        let min = pos2(inside.left(), inside.top() + top);
        let rect = Rect::from_min_max(min, pos2(end, min.y + 26.0));
        builder(rect, Layout::left_to_right(Align::Center))
    };
    title(&mut ui.new_child(line(12.0)));
    below(&mut ui.new_child(line(40.0)));
}

/// The name of what the page is about; `room` stays free after it.
pub(super) fn page_title(ui: &mut Ui, name: &str, room: f32) {
    let format = text::weighted(text::TITLE, text::SEMIBOLD, pal().ink);
    let galley = parts::text(ui, name, format, ui.available_width() - room);
    let cut = galley.elided;
    let label = ui.add(egui::Label::new(galley));
    if cut {
        label.on_hover_text(name);
    }
}

pub(super) fn small(content: impl Into<String>) -> RichText {
    RichText::new(content).size(text::SMALL).color(pal().muted)
}

fn header(ui: &mut Ui, task: &Task, scene: &mut Scene<'_>) {
    let (label, _) = state::label(task);
    let tone = match &task.state {
        State::Working if task.ask.is_some() => Tone::Warning,
        State::Working => Tone::Accent,
        State::Review if !task.reviewed => Tone::Warning,
        State::Conflicts(files) if !files.is_empty() => Tone::Warning,
        State::Review | State::Conflicts(_) | State::Merged | State::Proposed(_) => Tone::Success,
        State::Failed(_) => Tone::Error,
        _ => Tone::Neutral,
    };
    let mut plan = false;
    let mut click = None;
    let from = scene.plan.clone();
    title_bar(
        ui,
        |ui| {
            let badge = Badge::new(label.clone(), tone);
            let room = Badge::new(label.clone(), tone).width(ui) + 12.0;
            ui.spacing_mut().item_spacing.x = 12.0;
            page_title(ui, &task.title, room);
            let badge = ui.add(badge);
            if let Some(hint) = state::hint(task) {
                badge.on_hover_text(hint);
            }
        },
        |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if let Some(place) = &task.place {
                let branch = RichText::new(&place.branch).monospace();
                ui.label(branch.size(text::SMALL).color(pal().muted));
            }
            if let Some(from) = from {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(small(t!("tasks_panel.from_plan")));
                plan = ui.add(Link::new(from)).clicked();
                ui.add_space(7.0);
                ui.spacing_mut().item_spacing.x = 12.0;
            }
            let worked = task.time();
            let time = (worked.as_secs() > 0).then(|| {
                let time = minutes(worked);
                t!("tasks_panel.worked", time = time).into_owned()
            });
            let cost = (task.cost > 0.0).then(|| usage::dollars(task.cost));
            let facts: Vec<String> = time.into_iter().chain(cost).collect();
            if !facts.is_empty() {
                ui.add(egui::Label::new(small(facts.join(" \u{b7} "))).truncate());
            }
        },
        |ui| click = actions(ui, task),
    );
    if plan && let Some(source) = &task.source {
        click = Some(Click::Plan(source.clone()));
    }
    scene.click = click.or(scene.click.take());
}

/// Where the work goes, as the button says it.
fn deliver_label(task: &Task, outcome: Outcome) -> String {
    let target = task.place.as_ref().map(|place| &place.target);
    match (outcome, target) {
        (Outcome::Merge, Some(target)) => t!("tasks_panel.deliver.merge_to", target = target),
        (Outcome::Merge, None) => t!("tasks_panel.deliver.merge_to_branch"),
        (Outcome::PullRequest, _) if task.findings.is_empty() => t!("tasks_panel.deliver.pr"),
        (Outcome::PullRequest, _) => t!("tasks_panel.deliver.pr_anyway"),
    }
    .into_owned()
}

/// The actions that fit the state, from the right: the main one first.
fn actions(ui: &mut Ui, task: &Task) -> Option<Click> {
    let mut click = None;
    let has_place = task.place.is_some();
    let mut press = |ui: &mut Ui, button: ActionButton, hint: &str, action: Action| {
        if ui.add(button).on_hover_text(hint).clicked() {
            click = Some(Click::Do(action));
        }
    };
    match &task.state {
        State::Queued => press(
            ui,
            ActionButton::secondary(t!("tasks_panel.pause")),
            &t!("tasks_panel.pause.tooltip"),
            Action::Stop,
        ),
        State::Working => press(
            ui,
            ActionButton::secondary(t!("common.stop")).icon(MenuIcon::Stop),
            &t!("tasks_panel.stop.tooltip"),
            Action::Stop,
        ),
        State::Review => click = deliver(ui, task),
        State::Conflicts(_) => {
            press(
                ui,
                ActionButton::primary(t!("tasks_panel.finish_merge")),
                &t!("tasks_panel.finish_merge.tooltip"),
                Action::ContinueMerge,
            );
            press(
                ui,
                ActionButton::secondary(t!("tasks_panel.abort_merge")),
                &t!("tasks_panel.abort_merge.tooltip"),
                Action::AbortMerge,
            );
        }
        State::Stopped | State::Failed(_) if !has_place => {
            press(
                ui,
                ActionButton::primary(t!("tasks_panel.retry")).icon(MenuIcon::Refresh),
                &t!("tasks_panel.retry.tooltip"),
                Action::Retry,
            );
            press(
                ui,
                ActionButton::secondary(t!("tasks_panel.remove_from_list")),
                &t!("tasks_panel.remove.tooltip"),
                Action::Remove,
            );
        }
        State::Merged | State::Proposed(_) => press(
            ui,
            ActionButton::secondary(t!("tasks_panel.remove_from_list")),
            &t!("tasks_panel.remove_from_list.tooltip"),
            Action::Remove,
        ),
        _ => {}
    }
    if has_place && !task.state.running() && !matches!(task.state, State::Conflicts(_)) {
        let discard = ActionButton::danger_outlined(t!("tasks_panel.discard.start"));
        if ui
            .add(discard)
            .on_hover_text(t!("tasks_panel.discard.start.tooltip"))
            .clicked()
        {
            click = Some(Click::Discard);
        }
    }
    click
}

/// The main action after a review, with the other way in its menu.
fn deliver(ui: &mut Ui, task: &Task) -> Option<Click> {
    let mut click = None;
    let label = deliver_label(task, task.outcome);
    let width = ActionButton::primary(&*label).width(ui) + 34.0;
    let other = match task.outcome {
        Outcome::Merge => Outcome::PullRequest,
        Outcome::PullRequest => Outcome::Merge,
    };
    ui.allocate_ui(vec2(width, control::HEIGHT), |ui| {
        let button = SplitButton::primary(label, t!("tasks_panel.deliver.more"));
        let pressed = button.enabled(task.reviewed).show(ui, |ui| {
            for outcome in [task.outcome, other] {
                let item = Item::new(deliver_label(task, outcome));
                if item.one_of(outcome == task.outcome).chosen(ui) && outcome != task.outcome {
                    click = Some(Click::Do(Action::Outcome(outcome)));
                }
            }
        });
        let pressed = pressed.on_disabled_hover_text(t!("tasks_panel.deliver.review_first"));
        if pressed.clicked() {
            click = Some(Click::Do(Action::Deliver));
        }
    });
    click
}

fn heading(ui: &mut Ui, title: &str) {
    let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
    ui.label(egui::text::LayoutJob::single_section(
        title.to_owned(),
        format,
    ));
}

/// The left column: from the question that waits to what the agent should do next.
fn main(ui: &mut Ui, task: &mut Task, scene: &mut Scene<'_>) {
    let mut action = None;
    if let Some(ask) = &mut task.ask {
        action = permission::view(ui, ask, permission::Place::Worktree, None).map(Action::Answer);
    }
    if let State::Failed(reason) = &task.state {
        let title = t!("tasks_panel.state.failed");
        Message::error(reason).title(title).highest(160.0).show(ui);
    }
    if let Some(error) = &task.error {
        Message::error(error).highest(160.0).show(ui);
    }
    if let State::Conflicts(files) = &task.state {
        action = conflicts(ui, files).or(action);
    }
    if let State::Proposed(address) = &task.state
        && address.contains("://")
    {
        let message = Message::success(t!("tasks_panel.proposed.about"));
        message
            .title(t!("tasks_panel.state.proposed"))
            .show_with(ui, |ui| ui.add(Link::web(address, address)));
    }
    if !task.answer.is_empty() && !task.state.running() {
        answer(ui, task, scene);
    }
    if !task.files.is_empty() && task.state != State::Working {
        action = changes(ui, task).or(action);
    } else if matches!(
        task.state,
        State::Stopped | State::Failed(_) | State::Review
    ) && task.place.is_some()
    {
        // A list from an older version does not have the files.
        let show = ActionButton::secondary(t!("tasks_panel.show_changes")).icon(MenuIcon::Eye);
        if ui.add(show).clicked() {
            action = Some(Action::Review);
        }
    }
    if !task.findings.is_empty() && !task.state.running() {
        found(ui, &task.findings);
    }
    if let Some(turn) = task.turn.as_ref().filter(|turn| !turn.steps.is_empty()) {
        conversation::steps(ui, turn);
    }
    let waits = task.state == State::Queued || task.state == State::Preparing;
    if waits {
        ui.label(small(t!("tasks_panel.state.queued.tooltip")));
    }
    if task.place.is_some()
        && !task.state.running()
        && !matches!(task.state, State::Conflicts(_))
        && follow_up(ui, task)
    {
        action = Some(Action::FollowUp);
    }
    if let Some(action) = action {
        scene.click = Some(Click::Do(action));
    }
}

fn answer(ui: &mut Ui, task: &mut Task, scene: &mut Scene<'_>) {
    Card::new().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        heading(ui, &t!("tasks_panel.answer"));
        let pressed = task
            .shown
            .show(ui, scene.cache, &task.answer, &scene.around);
        if let Some(Pressed::Open(place)) = pressed {
            scene.click = Some(Click::Open(place));
        }
    });
}

fn conflicts(ui: &mut Ui, files: &[String]) -> Option<Action> {
    let mut action = None;
    let message = if files.is_empty() {
        Message::success(t!("tasks_panel.conflicts.done"))
    } else {
        Message::warning(t!("tasks_panel.state.conflicts.tooltip"))
    };
    message
        .title(t!("tasks_panel.conflicts"))
        .show_with(ui, |ui| {
            for (index, file) in files.iter().enumerate() {
                let link = ui.add(Link::new(file).code());
                if link
                    .on_hover_text(t!("tasks_panel.resolve.tooltip"))
                    .clicked()
                {
                    action = Some(Action::Resolve(index));
                }
            }
        });
    action
}

/// The changed files. One that the person has not opened yet has a dot.
fn changes(ui: &mut Ui, task: &Task) -> Option<Action> {
    let mut action = None;
    Card::new().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.set_height(control::TOOLBAR);
            ui.spacing_mut().item_spacing.x = control::GAP;
            heading(ui, &t!("tasks_panel.changes"));
            ui.add(Badge::count(task.files.len().to_string(), false));
            let sum = |of: fn(&Changed) -> usize| task.files.iter().map(of).sum::<usize>();
            let (added, removed) = (sum(|file| file.added), sum(|file| file.removed));
            ui.label(small(lines(added, removed)));
            // The checkout is gone once the work is delivered.
            if task.place.is_none() {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let all = ActionButton::secondary(t!("tasks_panel.show_changes"));
                let all = ui.add(all.toolbar().icon(MenuIcon::Eye));
                if all
                    .on_hover_text(t!("tasks_panel.show_changes.tooltip"))
                    .clicked()
                {
                    action = Some(Action::Review);
                }
            });
        });
        ui.add_space(6.0);
        for (index, file) in task.files.iter().enumerate() {
            if file_row(ui, task, file) {
                action = Some(Action::ReviewFile(index));
            }
        }
    });
    action.filter(|_| task.place.is_some())
}

fn lines(added: usize, removed: usize) -> String {
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("+{added}"));
    }
    if removed > 0 {
        parts.push(format!("\u{2212}{removed}"));
    }
    parts.join(" ")
}

fn file_row(ui: &mut Ui, task: &Task, file: &Changed) -> bool {
    let waits = task.state == State::Review && !task.seen.contains(&file.path);
    let spoken = if waits {
        t!("tasks_panel.file.new", path = file.path).into_owned()
    } else {
        file.path.clone()
    };
    let look = ListRow::new().height(row::DENSE + 2.0);
    let (rect, response) = look.show(ui, &spoken);
    let y = rect.center().y;
    let mark = pos2(rect.left() + 14.0, y);
    if waits {
        ui.painter().circle_filled(mark, 4.0, pal().accent);
    } else {
        super::paint_icon(ui, mark, Some(MenuIcon::Check), pal().green);
    }
    let count = ui.painter().layout_no_wrap(
        lines(file.added, file.removed),
        egui::FontId::proportional(text::SMALL),
        pal().muted,
    );
    let end = rect.right() - 8.0 - count.size().x;
    parts::paint_text(ui, &count, end, y);
    let mono = egui::FontId::monospace(text::SMALL);
    let left = rect.left() + 30.0;
    let place = (left, end - left - 8.0);
    if crate::chrome::text_cell(ui, rect, place, (&file.path, mono, look.ink())) {
        return response.on_hover_text(&file.path).clicked();
    }
    response.clicked()
}

fn found(ui: &mut Ui, findings: &[guard::Finding]) {
    let title = crate::i18n::plural("tasks_panel.findings", findings.len());
    Message::warning(t!("tasks_panel.findings.about"))
        .title(title)
        .show_with(ui, |ui| guard::list(ui, findings));
}

/// What the agent should change; true when it is to be sent.
fn follow_up(ui: &mut Ui, task: &mut Task) -> bool {
    let mut sent = false;
    Card::new().dense().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let id = egui::Id::unique(("task-follow-up", task.id));
        let field = TextField::new(&mut task.follow_up)
            .id(id)
            .rows(2)
            .hint(t!("tasks_panel.follow_up.hint"));
        ui.add(field);
        let ready = !task.follow_up.trim().is_empty();
        let focused = ui.memory(|memory| memory.has_focus(id));
        let command = egui::Modifiers::COMMAND;
        let keys = focused && ui.input_mut(|input| input.consume_key(command, egui::Key::Enter));
        ui.horizontal(|ui| {
            ui.label(small(t!("tasks_panel.follow_up.about")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let send = ActionButton::secondary(t!("tasks_panel.follow_up.send"));
                let send = ui.add(send.toolbar().icon(MenuIcon::Enter).enabled(ready));
                let send = send.on_hover_text(t!("tasks_panel.follow_up.send.tooltip"));
                sent = ready && (send.clicked() || keys);
            });
        });
    });
    sent
}

/// How far a step of the task is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Far {
    Not,
    Now,
    /// It is the turn of the person.
    Yours,
    Done,
    Failed,
}

/// The steps from the copy of the project to the delivery, with a note for each.
fn steps(task: &Task) -> [(String, String, Far); 5] {
    let state = &task.state;
    let copied = task.place.is_some() || state.finished();
    let stopped = matches!(state, State::Failed(_) | State::Stopped);
    let recorded = !task.commit.is_empty();
    let copy = match state {
        State::Preparing => Far::Now,
        State::Failed(_) if !copied => Far::Failed,
        _ if copied => Far::Done,
        _ => Far::Not,
    };
    let work = match state {
        State::Working if task.ask.is_some() => Far::Yours,
        State::Working => Far::Now,
        _ if stopped && copied && !recorded => Far::Failed,
        _ if copied => Far::Done,
        _ => Far::Not,
    };
    let commit = match state {
        State::Committing => Far::Now,
        State::Working => Far::Not,
        _ if recorded => Far::Done,
        _ => Far::Not,
    };
    let review = match state {
        State::Review if !task.reviewed => Far::Yours,
        State::Review | State::Delivering | State::Conflicts(_) => Far::Done,
        _ if state.finished() => Far::Done,
        _ => Far::Not,
    };
    let deliver = match state {
        State::Delivering => Far::Now,
        State::Conflicts(_) => Far::Yours,
        _ if state.finished() => Far::Done,
        _ => Far::Not,
    };
    let worked = task.time();
    let time = if worked.as_secs() > 0 {
        minutes(worked)
    } else {
        String::new()
    };
    let seen = match (review, task.files.len()) {
        (Far::Not, _) | (_, 0) => String::new(),
        (Far::Done, all) => t!("tasks_panel.step.seen", n = all, all = all).into_owned(),
        (_, all) => t!("tasks_panel.step.seen", n = task.seen.len(), all = all).into_owned(),
    };
    let last = match (task.outcome, &task.place) {
        (Outcome::Merge, Some(place)) => {
            t!("tasks_panel.step.merge_with", target = place.target)
        }
        (Outcome::Merge, None) => t!("tasks_panel.step.merge"),
        (Outcome::PullRequest, _) => t!("tasks_panel.step.pr"),
    };
    let hash = if commit == Far::Done {
        task.commit.clone()
    } else {
        String::new()
    };
    [
        (t!("tasks_panel.step.copy").into(), String::new(), copy),
        (t!("tasks_panel.step.work").into(), time, work),
        (t!("tasks_panel.step.commit").into(), hash, commit),
        (t!("tasks_panel.step.review").into(), seen, review),
        (last.into(), String::new(), deliver),
    ]
}

/// The right column: how far the task is, and what comes after the review.
fn aside(ui: &mut Ui, task: &mut Task, scene: &mut Scene<'_>) {
    Card::new().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        heading(ui, &t!("tasks_panel.steps"));
        ui.add_space(2.0);
        for (name, note, far) in steps(task) {
            step(ui, (&name, &note), far);
        }
    });
    let decides = matches!(
        task.state,
        State::Queued | State::Review | State::Stopped | State::Failed(_)
    );
    if !decides {
        return;
    }
    Card::new().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let title = t!("tasks_panel.after_review");
        heading(ui, &title);
        let mut outcome = task.outcome;
        let radio = Radio::new(title)
            .option(Outcome::Merge, t!("tasks_panel.outcome.merge"), "")
            .option(Outcome::PullRequest, t!("tasks_panel.outcome.pr"), "");
        if radio.show(ui, &mut outcome) {
            scene.click = Some(Click::Do(Action::Outcome(outcome)));
        }
    });
}

fn step(ui: &mut Ui, (name, note): (&str, &str), far: Far) {
    let size = vec2(ui.available_width(), row::DENSE);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let said = match far {
        Far::Not => t!("tasks_panel.far.not"),
        Far::Now => t!("tasks_panel.far.now"),
        Far::Yours => t!("tasks_panel.far.yours"),
        Far::Done => t!("tasks_panel.far.done"),
        Far::Failed => t!("tasks_panel.far.failed"),
    };
    let spoken = [name, note, &*said].map(str::to_owned);
    let spoken: Vec<String> = spoken.into_iter().filter(|part| !part.is_empty()).collect();
    let spoken = spoken.join(", ");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
    let y = rect.center().y;
    let at = pos2(rect.left() + 8.0, y);
    match far {
        Far::Not => state::circle(ui, at, pal().muted),
        Far::Now => super::paint_icon(ui, at, None, pal().accent),
        Far::Yours => state::dot(ui, at, pal().amber),
        Far::Done => super::paint_icon(ui, at, Some(MenuIcon::CircleCheck), pal().green),
        Far::Failed => super::paint_icon(ui, at, Some(MenuIcon::CircleX), pal().error),
    }
    let ink = if far == Far::Not {
        pal().muted
    } else {
        pal().ink
    };
    let left = rect.left() + 26.0;
    let format = egui::TextFormat::simple(egui::FontId::proportional(text::BODY), ink);
    let name = parts::text(ui, name, format, rect.right() - left);
    parts::paint_text(ui, &name, left, y);
    let left = left + name.size().x + 10.0;
    let small = egui::FontId::proportional(text::SMALL);
    let room = (left, rect.right() - left);
    crate::chrome::text_cell(ui, rect, room, (note, small, pal().muted));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree;

    fn far(task: &Task) -> [Far; 5] {
        steps(task).map(|(_, _, far)| far)
    }

    #[test]
    fn the_steps_say_whose_turn_it_is() {
        let mut task = Task::default();
        assert_eq!(far(&task), [Far::Not; 5]);
        task.place = Some(worktree::Place {
            slug: "a".into(),
            branch: "neruvik/a".into(),
            target: "main".into(),
        });
        task.state = State::Working;
        assert_eq!(
            far(&task),
            [Far::Done, Far::Now, Far::Not, Far::Not, Far::Not]
        );
        task.commit = "a81f3c".into();
        task.state = State::Review;
        assert_eq!(
            far(&task),
            [Far::Done, Far::Done, Far::Done, Far::Yours, Far::Not]
        );
        task.reviewed = true;
        task.state = State::Conflicts(vec!["a.rs".into()]);
        assert_eq!(far(&task)[3..], [Far::Done, Far::Yours]);
        task.place = None;
        task.state = State::Merged;
        assert_eq!(far(&task), [Far::Done; 5]);
        let mut failed = Task::default();
        failed.state = State::Failed("no git".into());
        assert_eq!(far(&failed)[0], Far::Failed);
    }
}
