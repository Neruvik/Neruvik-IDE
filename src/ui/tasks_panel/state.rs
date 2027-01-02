//! How the state of a task is said and drawn.

use super::paint_icon;
use crate::tasks::{Group, Outcome, State, Task};
use crate::ui::menu_icons::MenuIcon;
use crate::{Ui, pal};
use egui::{Color32, Pos2, Stroke, vec2};
use std::borrow::Cow;
use std::time::Duration;

pub(super) fn group_title(group: Group) -> Cow<'static, str> {
    match group {
        Group::Waiting => t!("tasks_panel.group.waiting"),
        Group::Working => t!("tasks_panel.group.working"),
        Group::Queued => t!("tasks_panel.group.queued"),
        Group::Delivered => t!("tasks_panel.group.delivered"),
    }
}

/// What the task is doing, in words, and its color.
pub(super) fn label(task: &Task) -> (String, Color32) {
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
        State::Failed(_) => (state("failed"), pal().error),
        State::Stopped => (state("stopped"), pal().muted),
    }
}

/// What the state means for the person, where its name alone does not say what comes next.
pub(super) fn hint(task: &Task) -> Option<String> {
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

/// What the row in the list says beside the state.
pub(super) fn remark(task: &Task) -> Option<String> {
    match &task.state {
        State::Working if task.ask.is_none() => Some(minutes(task.time())),
        State::Review if !task.files.is_empty() => {
            Some(crate::i18n::plural("tasks_panel.files", task.files.len()))
        }
        State::Failed(reason) => reason.lines().next().map(str::to_owned),
        _ => None,
    }
}

/// How long something took, in minutes once it is one.
pub(super) fn minutes(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds < 60 {
        format!("{} s", seconds.max(1))
    } else {
        format!("{} min", seconds / 60)
    }
}

/// The state as a shape of its own, so that the color is not all there is.
pub(super) fn mark(ui: &Ui, at: Pos2, task: &Task) {
    let icon = |icon, color| paint_icon(ui, at, Some(icon), color);
    match &task.state {
        State::Queued => icon(MenuIcon::History, pal().muted),
        State::Working if task.ask.is_some() => icon(MenuIcon::ShieldAlert, pal().amber),
        state if state.running() => paint_icon(ui, at, None, pal().accent),
        State::Review if task.reviewed => dot(ui, at, pal().green),
        State::Review => dot(ui, at, pal().amber),
        State::Conflicts(files) if files.is_empty() => icon(MenuIcon::CircleCheck, pal().green),
        State::Conflicts(_) => icon(MenuIcon::Warning, pal().amber),
        State::Failed(_) => icon(MenuIcon::CircleX, pal().error),
        State::Stopped => {
            circle(ui, at, pal().muted);
            let square = egui::Rect::from_center_size(at, vec2(4.5, 4.5));
            ui.painter().rect_filled(square, 1.0, pal().muted);
        }
        _ => icon(MenuIcon::CircleCheck, pal().green),
    }
}

/// Nothing happened yet.
pub(super) fn circle(ui: &Ui, at: Pos2, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    ui.painter().circle_stroke(at, 6.0, stroke);
}

/// It is the turn of the person.
pub(super) fn dot(ui: &Ui, at: Pos2, color: Color32) {
    circle(ui, at, color);
    ui.painter().circle_filled(at, 2.0, color);
}
