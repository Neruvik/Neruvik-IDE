//! The tabs of the Output panel: one for each run, with its state, and what can be done with the
//! one that is shown.

use crate::button::IconButton;
use crate::execution::{RunId, State};
use crate::tabs::{Tab, TabStrip};
use crate::theme::{control, text};
use crate::{App, Color32, Context, FontId, Stroke, Ui, chrome, pal};
use egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Beside the words that say the state.
const GAP: f32 = 6.0;
/// The panel has to be this wide to say the state in words.
const ROOMY: f32 = 460.0;

/// What the person asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Click {
    Show(RunId),
    Close(RunId),
    Again(RunId),
    Stop(RunId),
}

/// A run as its tab shows it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent way a tab is drawn"
)]
struct Entry {
    id: RunId,
    title: String,
    state: State,
    /// It starts again once it has ended.
    restarts: bool,
    /// The agent repairs what it shows.
    fixed: bool,
    shown: bool,
    /// It has results of tests.
    tests: bool,
}

impl Entry {
    fn active(&self) -> bool {
        matches!(self.state, State::Running | State::Stopping)
    }

    fn state_name(&self) -> std::borrow::Cow<'static, str> {
        match self.state {
            State::Stopping if self.restarts => t!("dock.run.restarting"),
            State::Stopping => t!("dock.run.stopping"),
            State::Running => t!("dock.run.running"),
            State::Passed => t!("dock.run.passed"),
            State::Failed => t!("dock.run.failed"),
            State::Stopped => t!("dock.run.stopped"),
        }
    }
}

/// The mark of a state. Each has its own shape, so that the color is not all there is.
fn mark(ui: &Ui, at: Pos2, state: State) {
    let line = |points: &[(f32, f32)], color: Color32| {
        let points = points.iter().map(|(x, y)| at + vec2(*x, *y)).collect();
        let shape = egui::Shape::line(points, Stroke::new(1.6_f32, color));
        ui.painter().add(shape);
    };
    match state {
        State::Running => chrome::paint_play(ui, at, 0.8, pal().green),
        State::Stopping => {
            let stroke = Stroke::new(1.6_f32, pal().amber);
            ui.painter().circle_stroke(at, 3.6, stroke);
        }
        State::Passed => line(&[(-4.0, 0.0), (-1.0, 3.0), (4.0, -3.5)], pal().green),
        State::Failed => {
            line(&[(-3.2, -3.2), (3.2, 3.2)], pal().error);
            line(&[(3.2, -3.2), (-3.2, 3.2)], pal().error);
        }
        State::Stopped => {
            let square = Rect::from_center_size(at, vec2(7.0, 7.0));
            ui.painter().rect_filled(square, 1.5, pal().muted);
        }
    }
}

fn run_tab(entry: &Entry) -> Tab<Option<RunId>> {
    let state = entry.state;
    let name = t!(
        "dock.run.tab",
        name = entry.title,
        state = entry.state_name()
    );
    let tab = Tab::new(Some(entry.id), entry.title.clone())
        .about(entry.id)
        .icon(move |ui, center, _| mark(ui, center, state))
        .name(name.clone())
        .hint(name);
    // One that runs is stopped first, and the agent still needs the one that it repairs.
    if entry.active() || entry.fixed {
        tab
    } else {
        tab.closable(t!("dock.run.close", name = entry.title))
    }
}

/// The tabs on the left, and the buttons of the shown run on the right. Also the shown tab.
fn strip(ui: &mut Ui, entries: &[Entry]) -> (Option<Click>, egui::Id) {
    let shown = entries.iter().find(|entry| entry.shown);
    // A run with tests has its buttons in the bar of the results.
    let buttons = shown.filter(|entry| !entry.tests);
    let state = buttons
        .filter(|_| ui.available_width() >= ROOMY)
        .map(|entry| {
            let font = FontId::proportional(text::SMALL);
            let name = entry.state_name().into_owned();
            ui.painter().layout_no_wrap(name, font, pal().muted)
        });
    let words = state.as_ref().map_or(0.0, |state| state.size().x + GAP);
    let room = buttons.map_or(0.0, |_| 2.0 * (control::TOOLBAR + 2.0) + words + GAP);
    let mut value = shown.map(|entry| entry.id);
    let tabs = entries.iter().map(run_tab);
    let strip = TabStrip::new(t!("dock.run.tabs"), tabs)
        .room(room)
        .show(ui, &mut value);
    let mut click = strip.closed.flatten().map(Click::Close);
    if strip.pressed {
        click = click.or(value.map(Click::Show));
    }
    if let Some(entry) = buttons {
        let bar = strip.rest;
        let bar = bar.with_min_x(bar.right() - room + GAP);
        if let Some(state) = state {
            let at = pos2(bar.left(), bar.center().y - state.size().y / 2.0);
            ui.painter().galley(at, state, pal().muted);
        }
        let bar = bar.with_min_x(bar.left() + words);
        click = shown_buttons(ui, bar, entry).or(click);
    }
    (click, strip.selected)
}

/// Run again and Stop, from the left of `bar`.
fn shown_buttons(ui: &mut Ui, bar: Rect, entry: &Entry) -> Option<Click> {
    let id = ui.scope_id().with("run-buttons");
    let place = |at: f32| {
        let left = bar.left() + at * (control::TOOLBAR + 2.0);
        let center = pos2(left + control::TOOLBAR / 2.0, bar.center().y);
        Rect::from_center_size(center, Vec2::splat(control::TOOLBAR))
    };
    let mut click = None;
    let name = &entry.title;
    let again = !entry.fixed && entry.state != State::Stopping;
    let run = IconButton::run(t!("dock.run.again", name = name)).enabled(again);
    if run.show_at(ui, id.with("again"), place(0.0)).clicked() {
        click = Some(Click::Again(entry.id));
    }
    // The button beside it does not move when this one goes away, where a second click would
    // press it.
    if entry.state == State::Running || entry.restarts {
        let stop = IconButton::stop(t!("dock.run.stop", name = name));
        if stop.show_at(ui, id.with("stop"), place(1.0)).clicked() {
            click = Some(Click::Stop(entry.id));
        }
    }
    click
}

impl App {
    /// Draws the tabs of the runs, and does what was clicked in them. Gives the shown tab.
    pub(super) fn output_tabs(&mut self, ui: &mut Ui, ctx: &Context) -> Option<egui::Id> {
        let runs = &self.execution.runs;
        let shown = runs.shown().map(|tab| tab.id);
        let entries: Vec<_> = runs
            .tabs()
            .iter()
            .map(|tab| Entry {
                id: tab.id,
                title: tab.title(),
                state: tab.console.state(),
                restarts: runs.waits_to_restart(tab.id),
                fixed: self.is_being_fixed(tab.id),
                shown: shown == Some(tab.id),
                tests: tab.tests.is_some(),
            })
            .collect();
        if entries.is_empty() {
            return None;
        }
        let (click, selected) = strip(ui, &entries);
        match click {
            Some(Click::Show(id)) => self.execution.runs.show(id),
            Some(Click::Close(id)) => self.close_run(id),
            Some(Click::Again(id)) => self.run_again(id, ctx),
            Some(Click::Stop(id)) => self.execution.runs.stop_for_good(id),
            None => {}
        }
        Some(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    fn entry(index: usize, state: State) -> Entry {
        Entry {
            id: RunId::numbered(index as u64),
            title: format!("A configuration with a very long name {index}"),
            state,
            restarts: false,
            fixed: index == 2,
            shown: index == 9,
            tests: false,
        }
    }

    #[test]
    fn many_runs_with_long_names_fit_a_narrow_panel_and_the_keyboard_reaches_them() {
        let mut entries: Vec<_> = (0..12).map(|index| entry(index, State::Passed)).collect();
        entries[9].state = State::Running;
        let mut harness = Harness::builder()
            .with_size(vec2(320.0, 60.0))
            .build_ui_state(
                move |ui, clicks: &mut Vec<Click>| clicks.extend(strip(ui, &entries).0),
                Vec::new(),
            );
        harness.run();
        let title = |index: usize| format!("A configuration with a very long name {index}");
        let tab = |index, state: &str| {
            let state = t!(state);
            t!("dock.run.tab", name = title(index), state = state).into_owned()
        };
        let again = t!("dock.run.again", name = title(9)).into_owned();
        let stop = t!("dock.run.stop", name = title(9)).into_owned();
        let again = harness.get_by_label(&again).rect();
        let shown = harness.get_by_label(&tab(9, "dock.run.running")).rect();
        // The buttons stay, and the shown tab was scrolled into view.
        assert!(harness.get_by_label(&stop).rect().right() <= 320.0);
        assert!(
            shown.left() >= 0.0 && shown.left() < again.left(),
            "{shown:?}"
        );

        harness.get_by_label(&tab(1, "dock.run.passed")).focus();
        harness.run();
        let focused = harness.get_by_label(&tab(1, "dock.run.passed")).rect();
        assert!(focused.left() >= 0.0 && focused.left() < again.left());
        harness.key_press(egui::Key::Enter);
        harness.run();
        harness.key_press(egui::Key::Delete);
        harness.run();
        let id = RunId::numbered(1);
        assert_eq!(*harness.state(), [Click::Show(id), Click::Close(id)]);
        // One that runs, and the one that the agent repairs, cannot be closed.
        for index in [9, 2] {
            let close = t!("dock.run.close", name = title(index)).into_owned();
            assert!(harness.query_by_label(&close).is_none());
        }
    }
}
