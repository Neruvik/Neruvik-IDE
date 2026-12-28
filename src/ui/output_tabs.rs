//! The tabs of the Output panel: one for each run, with its state, and what can be done with the
//! one that is shown.

use crate::button::IconButton;
use crate::execution::{RunId, State};
use crate::{App, Color32, Context, FontId, RichText, Stroke, Ui, chrome, pal};
use egui::{Align, Layout, Pos2, Rect, Response, Role, Sense, WidgetInfo, pos2, vec2};

const HEIGHT: f32 = 28.0;
/// The widest name of a run; a longer one is cut and shown whole over the pointer.
const NAME: f32 = 170.0;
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

/// The button that closes a tab, inside it.
fn close_button(ui: &Ui, tab: Rect, entry: &Entry) -> Response {
    let rect = Rect::from_center_size(tab.right_center() - vec2(14.0, 0.0), vec2(18.0, 18.0));
    let id = ui.scope_id().with(("close-run", entry.id));
    let response = ui.interact(rect, id, Sense::click());
    let name = t!("dock.run.close", name = entry.title);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &*name));
    let lit = response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(rect, 4.0, pal().hover);
    }
    let ink = if lit { pal().ink } else { pal().muted };
    let font = FontId::proportional(13.0);
    let middle = egui::Align2::CENTER_CENTER;
    ui.painter().text(rect.center(), middle, "×", font, ink);
    response.on_hover_text(&*name)
}

fn run_tab(ui: &mut Ui, entry: &Entry, reveal: bool) -> Option<Click> {
    // One that runs is stopped first, and the agent still needs the one that it repairs.
    let closes = !entry.active() && !entry.fixed;
    let ink = if entry.shown { pal().ink } else { pal().muted };
    let font = FontId::proportional(12.5);
    let mut job = egui::text::LayoutJob::simple_singleline(entry.title.clone(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(NAME);
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let end = if closes { 27.0 } else { 10.0 };
    let size = vec2(24.0 + galley.size().x + end, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let state = entry.state_name();
    let name = t!("dock.run.tab", name = entry.title, state = state);
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, entry.shown, &*name));
    if response.hovered() || response.has_focus() {
        let border = if response.has_focus() {
            Stroke::new(1.0_f32, pal().accent)
        } else {
            Stroke::NONE
        };
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect(rect, 5.0, pal().card, border, inside);
    }
    if entry.shown {
        chrome::underline(ui, rect, 6.0, pal().accent);
    }
    mark(ui, pos2(rect.left() + 13.0, rect.center().y), entry.state);
    let at = pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
    if reveal || response.gained_focus() {
        ui.scroll_to_rect(rect, None);
    }
    let response = response.on_hover_text(&*name);
    let close = closes.then(|| close_button(ui, rect, entry));
    if close.is_some_and(|close| close.clicked()) || closes && response.middle_clicked() {
        Some(Click::Close(entry.id))
    } else {
        response.clicked().then_some(Click::Show(entry.id))
    }
}

/// The tabs on the left, and the buttons of the shown run on the right.
fn strip(ui: &mut Ui, entries: &[Entry]) -> Option<Click> {
    let mut click = None;
    let shown = entries.iter().find(|entry| entry.shown);
    let roomy = ui.available_width() >= ROOMY;
    let size = vec2(ui.available_width(), HEIGHT + 2.0);
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // A run with tests has its buttons in the bar of the results.
        if let Some(entry) = shown.filter(|entry| !entry.tests) {
            click = shown_buttons(ui, entry, roomy);
        }
        ui.add_space(6.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            // The one that was just shown, or ended and got its ×, comes into view once; then the
            // person scrolls.
            let memory = ui.scope_id().with("shown-run");
            let now = shown.map(|entry| (entry.id, entry.active()));
            let before = ui.data(|data| data.get_temp::<Option<(RunId, bool)>>(memory));
            ui.data_mut(|data| data.insert_temp(memory, now));
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt("run-tabs")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for entry in entries {
                            let reveal = entry.shown && before != Some(now);
                            let clicked = ui.push_id(entry.id, |ui| run_tab(ui, entry, reveal));
                            click = clicked.inner.or(click);
                        }
                    });
                });
        });
    });
    click
}

fn shown_buttons(ui: &mut Ui, entry: &Entry, roomy: bool) -> Option<Click> {
    let mut click = None;
    let name = &entry.title;
    let stops = entry.state == State::Running || entry.restarts;
    if !stops {
        // The button beside it does not move here, where a second click would press it.
        ui.allocate_space(vec2(28.0, 28.0));
    } else if ui
        .add(IconButton::stop(t!("dock.run.stop", name = name)))
        .clicked()
    {
        click = Some(Click::Stop(entry.id));
    }
    let again = !entry.fixed && entry.state != State::Stopping;
    let run = IconButton::run(t!("dock.run.again", name = name)).enabled(again);
    if ui.add(run).clicked() {
        click = Some(Click::Again(entry.id));
    }
    if roomy {
        ui.add_space(4.0);
        let state = RichText::new(entry.state_name()).size(12.0);
        ui.label(state.color(pal().muted));
    }
    click
}

impl App {
    /// Draws the tabs of the runs, and does what was clicked in them.
    pub(super) fn output_tabs(&mut self, ui: &mut Ui, ctx: &Context) {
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
            return;
        }
        match strip(ui, &entries) {
            Some(Click::Show(id)) => self.execution.runs.show(id),
            Some(Click::Close(id)) => self.close_run(id),
            Some(Click::Again(id)) => self.run_again(id, ctx),
            Some(Click::Stop(id)) => self.execution.runs.stop_for_good(id),
            None => {}
        }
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
                move |ui, clicks: &mut Vec<Click>| clicks.extend(strip(ui, &entries)),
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
        let close = t!("dock.run.close", name = title(1)).into_owned();
        harness.get_by_label(&close).focus();
        harness.key_press(egui::Key::Enter);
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
