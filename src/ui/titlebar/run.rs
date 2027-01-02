//! The run control of the title bar: the chosen configuration, what became of its last run and
//! the buttons for it are one control, with a menu of what runs and what can.

use super::super::menu_icons::MenuIcon;
use super::super::menu_list::{self, Pressed, Row, Side};
use super::super::parts::{self, Part, Strip};
use super::{Action, HEIGHT, press};
use crate::Dock;
use crate::button::IconButton;
use crate::execution::{Key, RunId, State, Tab};
use crate::menu;
use crate::theme::{control, radius, text};
use crate::{App, RunConfig, RunTarget, i18n, pal, runs};
use egui::{Color32, CornerRadius, PopupCloseBehavior, Rect, Stroke, StrokeKind, Ui, pos2, vec2};
use std::sync::Arc;
use std::time::Duration;

const MENU_WIDTH: f32 = 400.0;
/// How high the configurations in the menu get before they scroll.
const MENU_HEIGHT: f32 = 330.0;
/// The width of a button at the end of the control.
const SEGMENT: f32 = 32.0;
/// The name of a configuration is cut where it gets wider.
const NAME: f32 = 170.0;
/// The room at the left end of the control, and before its first button.
const PADDING: (f32, f32) = (10.0, 6.0);
const GAP: f32 = 8.0;

/// What became of the chosen configuration.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Outcome {
    /// It did not run yet.
    None,
    /// With the tests that ended, and of how many, for a run of tests.
    Running(Option<(usize, Option<usize>)>),
    Stopping,
    /// With how many tests passed.
    Passed(Option<usize>),
    /// With how many tests failed, and whether the agent can repair it now.
    Failed {
        tests: Option<usize>,
        fixable: Option<RunId>,
    },
    Stopped,
    /// The agent repairs what failed, with the number of the attempt.
    Fixing(usize),
}

/// What the control shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chosen {
    /// None when no configuration is chosen.
    pub name: Option<String>,
    /// The run target, or this computer.
    pub place: String,
    pub outcome: Outcome,
    pub time: Option<Duration>,
    /// How many other runs go.
    pub others: usize,
    /// Another run can start beside the one that goes.
    pub several: bool,
}

/// How much of what the control knows it shows, by the room there is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Detail {
    Full,
    Short,
    Least,
}

impl Chosen {
    fn goes(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::Running(_) | Outcome::Stopping | Outcome::Fixing(_)
        )
    }

    /// The color of the whole control. A run that passed or was stopped needs no attention.
    fn tint(&self) -> Option<Color32> {
        match self.outcome {
            Outcome::Running(_) | Outcome::Stopping => Some(pal().green),
            Outcome::Failed { .. } => Some(pal().error),
            Outcome::Fixing(_) => Some(pal().accent),
            Outcome::None | Outcome::Passed(_) | Outcome::Stopped => None,
        }
    }

    /// How far a run of tests got.
    fn progress(&self) -> Option<f32> {
        match self.outcome {
            Outcome::Running(Some((done, Some(all)))) if all > 0 => Some(done as f32 / all as f32),
            _ => None,
        }
    }

    fn mark(&self) -> Option<Part> {
        let p = pal();
        Some(match self.outcome {
            Outcome::None => return None,
            Outcome::Running(Some(_)) => Part::Ring(self.progress(), p.green),
            Outcome::Running(None) => Part::Dot(p.green, 8.0),
            Outcome::Stopping => Part::Ring(None, p.muted),
            Outcome::Passed(_) => Part::Icon(MenuIcon::Check, p.green),
            Outcome::Failed { .. } => Part::Icon(MenuIcon::X, p.error),
            Outcome::Stopped => Part::Icon(MenuIcon::Stop, p.muted),
            Outcome::Fixing(_) => Part::Ring(None, p.accent),
        })
    }

    /// What is said after the name, and the time, which changes while it runs.
    fn texts(&self, detail: Detail) -> (Option<String>, Option<String>) {
        let full = detail == Detail::Full;
        if detail == Detail::Least {
            return (None, None);
        }
        let clock = self.time.map(clock);
        let took = self.time.map(super::super::results::run_time);
        match self.outcome {
            Outcome::None => (full.then(|| self.place.clone()), None),
            Outcome::Running(tests) => {
                let tests = tests
                    .filter(|_| full)
                    .map(|(done, all)| tests_text(done, all));
                (tests, clock)
            }
            Outcome::Stopping => (Some(t!("dock.run.stopping").into_owned()), None),
            Outcome::Passed(tests) => {
                let tests = tests.filter(|_| full).map(tests_passed);
                let parts: Vec<_> = tests.into_iter().chain(took).collect();
                (
                    Some(parts.join(" · ")).filter(|text| !text.is_empty()),
                    None,
                )
            }
            Outcome::Failed { tests, .. } => {
                let text = tests.map_or_else(
                    || t!("dock.run.failed").into_owned(),
                    |count| i18n::plural("titlebar.run.failed", count),
                );
                (Some(text), None)
            }
            Outcome::Stopped => (Some(t!("dock.run.stopped").into_owned()), None),
            Outcome::Fixing(attempt) => {
                let max = crate::agent::ATTEMPTS;
                let text = t!("titlebar.run.fixing", attempt = attempt, max = max);
                (Some(text.into_owned()), None)
            }
        }
    }

    /// All of it in words, for the tooltip and a screen reader.
    fn description(&self) -> String {
        let (text, clock) = self.texts(Detail::Full);
        let state = match self.outcome {
            Outcome::Running(_) => Some(t!("dock.run.running").into_owned()),
            Outcome::Passed(_) => Some(t!("dock.run.passed").into_owned()),
            _ => None,
        };
        let place = (self.outcome != Outcome::None).then(|| self.place.clone());
        let others =
            (self.others > 0).then(|| t!("titlebar.run.others", count = self.others).into_owned());
        let all = [state, text, clock, place, others];
        all.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    fn strip(&self, ui: &Ui, detail: Detail, muted: bool, name: f32) -> Strip {
        let p = pal();
        let (ink, tinted) = if muted {
            (p.muted, p.muted)
        } else {
            (
                p.ink,
                if self.tint().is_some() {
                    p.ink
                } else {
                    p.muted
                },
            )
        };
        let title = self.name.clone();
        let title = title.unwrap_or_else(|| t!("titlebar.run.none").into_owned());
        let mut parts: Vec<_> = self.mark().into_iter().collect();
        parts.push(Part::Text(parts::name(ui, &title, ink, name)));
        let (text, time) = self.texts(detail);
        let small = |text: &str, color| parts::plain(ui, text, text::SMALL, color);
        parts.extend(text.map(|text| Part::Text(small(&text, tinted))));
        if let Some(time) = time {
            let format = egui::TextFormat::simple(egui::FontId::monospace(text::SMALL), p.muted);
            parts.push(Part::Text(parts::text(ui, &time, format, f32::INFINITY)));
        }
        if self.others > 0 {
            let count = format!("+{}", self.others);
            parts.push(Part::badge(ui, &count, p.active, p.active_ink));
        }
        parts.push(Part::Icon(MenuIcon::ChevronDown, p.muted));
        Strip { parts, gap: GAP }
    }
}

/// `128 of 214`, or only how many ended.
fn tests_text(done: usize, all: Option<usize>) -> String {
    all.map_or_else(
        || done.to_string(),
        |all| t!("titlebar.run.progress", done = done, all = all).into_owned(),
    )
}

fn tests_passed(count: usize) -> String {
    i18n::plural("titlebar.run.tests", count)
}

/// `0:12`, or with hours for what runs long.
fn clock(time: Duration) -> String {
    let (minutes, seconds) = (time.as_secs() / 60, time.as_secs() % 60);
    if minutes >= 60 {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The buttons at the end of the control.
#[derive(Clone, Copy, PartialEq)]
enum Button {
    Fix(RunId),
    Stop,
    Run,
}

/// What the control shows and where.
pub(super) struct Control {
    chosen: Chosen,
    strip: Strip,
    buttons: Vec<(Button, f32)>,
    fix_label: Option<Arc<egui::Galley>>,
}

impl Control {
    /// The control with as much as fits in `room`.
    pub(super) fn new(ui: &Ui, chosen: &Chosen, muted: bool, room: f32) -> Self {
        let mut buttons = Vec::new();
        if let Outcome::Failed {
            fixable: Some(run), ..
        } = chosen.outcome
        {
            buttons.push(Button::Fix(run));
        }
        if chosen.goes() {
            buttons.push(Button::Stop);
        }
        buttons.push(Button::Run);
        let label = parts::text(
            ui,
            &t!("titlebar.run.fix_short"),
            text::weighted(text::SMALL, text::SEMIBOLD, pal().ink),
            f32::INFINITY,
        );
        let mut best = None;
        for detail in [Detail::Full, Detail::Short, Detail::Least] {
            let fix_label = (detail == Detail::Full).then(|| Arc::clone(&label));
            let fix = fix_label
                .as_ref()
                .map_or(SEGMENT, |label| 20.0 + control::ICON + 6.0 + label.size().x);
            let buttons: Vec<_> = buttons
                .iter()
                .map(|button| match button {
                    Button::Fix(_) => (*button, fix),
                    Button::Stop | Button::Run => (*button, SEGMENT),
                })
                .collect();
            let make = |name| Self {
                strip: chosen.strip(ui, detail, muted, name),
                chosen: chosen.clone(),
                buttons: buttons.clone(),
                fix_label: fix_label.clone(),
            };
            let made = make(NAME);
            let over = made.width() - room;
            if over <= 0.0 {
                return made;
            }
            best = Some(if detail == Detail::Least {
                make((NAME - over).max(40.0))
            } else {
                made
            });
        }
        best.expect("there is a least detail")
    }

    pub(super) fn width(&self) -> f32 {
        let buttons: f32 = self.buttons.iter().map(|(_, width)| width + 1.0).sum();
        self.body() + buttons
    }

    fn body(&self) -> f32 {
        PADDING.0 + self.strip.width() + PADDING.1
    }

    /// Draws it in `rect`. The menu is drawn by `menu` while it is open.
    pub(super) fn show(
        &self,
        ui: &mut Ui,
        rect: Rect,
        bar: Rect,
        menu: impl FnOnce(&mut Ui) -> Option<Action>,
    ) -> Option<Action> {
        let p = pal();
        let tint = self.chosen.tint();
        let fill = tint.map_or(p.card, |tint| p.card.lerp_to_gamma(tint, 0.13));
        let line = tint.map_or(p.line, |tint| fill.lerp_to_gamma(tint, 0.55));
        let round = radius::CONTROL;
        ui.painter().rect_filled(rect, round, fill);
        let mut action = None;

        let body = Rect::from_min_size(rect.min, vec2(self.body(), rect.height()));
        let none = t!("titlebar.run.none");
        let name = self.chosen.name.as_deref().unwrap_or(&none);
        let response = press(ui, body, "run-configuration", name);
        let description = self.chosen.description();
        parts::describe(ui, &response, &description);
        let left = CornerRadius {
            nw: round,
            sw: round,
            ..CornerRadius::ZERO
        };
        let open = menu_list::is_open(&response);
        paint_touch(ui, &response, open, left, fill);
        self.strip
            .paint(ui, body.left() + PADDING.0, body.center().y);

        let mut x = body.right();
        let last = self.buttons.len() - 1;
        for (at, (button, width)) in self.buttons.iter().enumerate() {
            let stroke = Stroke::new(1.0_f32, line);
            ui.painter()
                .vline(x + 0.5, rect.y_range().shrink(1.0), stroke);
            let place = Rect::from_min_size(pos2(x + 1.0, rect.top()), vec2(*width, HEIGHT));
            let corners = if at == last {
                CornerRadius {
                    ne: round,
                    se: round,
                    ..CornerRadius::ZERO
                }
            } else {
                CornerRadius::ZERO
            };
            if self.button(ui, *button, place, corners, fill) {
                action = Some(match button {
                    Button::Fix(run) => Action::Fix(*run),
                    Button::Stop if matches!(self.chosen.outcome, Outcome::Fixing(_)) => {
                        Action::StopFixing
                    }
                    Button::Stop => Action::Stop,
                    Button::Run => Action::RunChosen,
                });
            }
            x = place.right();
        }
        if let (Some(progress), Some(tint)) = (self.chosen.progress(), tint) {
            // The rounding of the control cuts the line at its ends.
            let size = vec2(rect.width() * progress, 2.0);
            let part = Rect::from_min_size(rect.left_bottom() - vec2(0.0, 2.0), size);
            ui.painter()
                .with_clip_rect(part)
                .rect_filled(rect, round, tint);
        }
        ui.painter()
            .rect_stroke(rect, round, Stroke::new(1.0_f32, line), StrokeKind::Inside);
        parts::inner_ring(ui, &response, round);
        if !open {
            let hint = format!("{name}\n{description}");
            response.clone().on_hover_text(hint.trim_end());
        }
        let anchor = Rect::from_min_max(rect.min, pos2(rect.right(), bar.bottom()));
        if response.clicked() && !open {
            action = Some(Action::Detect);
        }
        let picked = menu_list::popup(
            &response,
            (anchor, Side::Right),
            MENU_WIDTH,
            PopupCloseBehavior::CloseOnClick,
            menu,
        );
        picked.flatten().or(action)
    }

    /// One of the buttons; true when pressed.
    fn button(
        &self,
        ui: &mut Ui,
        button: Button,
        rect: Rect,
        corners: CornerRadius,
        fill: Color32,
    ) -> bool {
        let p = pal();
        let fixing = matches!(self.chosen.outcome, Outcome::Fixing(_));
        let can = match button {
            Button::Run => self.chosen.name.is_some() && !fixing,
            Button::Stop => self.chosen.outcome != Outcome::Stopping,
            Button::Fix(_) => true,
        };
        let again = self.chosen.goes() && !self.chosen.several && !fixing;
        let (id, icon, color, name) = match button {
            Button::Fix(_) => (
                "run-fix",
                MenuIcon::Agent,
                p.accent,
                t!("titlebar.run.fix_short"),
            ),
            Button::Stop if fixing => ("run-stop", MenuIcon::Stop, p.error, t!("agent.fix.stop")),
            Button::Stop => ("run-stop", MenuIcon::Stop, p.error, t!("common.stop")),
            Button::Run if again => (
                "run-start",
                MenuIcon::Again,
                p.ink,
                t!("titlebar.run.tooltip"),
            ),
            Button::Run => (
                "run-start",
                MenuIcon::Play,
                p.green,
                t!("titlebar.run.tooltip"),
            ),
        };
        let pressed = ui
            .add_enabled_ui(can, |ui| {
                let response = press(ui, rect, id, &name);
                paint_touch(ui, &response, false, corners, fill);
                let color = if can {
                    color
                } else {
                    p.muted.gamma_multiply(0.7)
                };
                let icon = Part::Icon(icon, color);
                match &self.fix_label {
                    Some(label) if matches!(button, Button::Fix(_)) => {
                        let parts = vec![icon, Part::Text(Arc::clone(label))];
                        let strip = Strip { parts, gap: 6.0 };
                        strip.paint(ui, rect.left() + 10.0, rect.center().y);
                    }
                    _ => icon.paint(ui, rect.center().x - control::ICON / 2.0, rect.center().y),
                }
                parts::inner_ring(ui, &response, radius::CONTROL);
                let hint = match button {
                    Button::Fix(_) => t!("agent.fix.button.tooltip"),
                    Button::Stop | Button::Run => name.clone(),
                };
                let run = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::F10);
                let run = matches!(button, Button::Run).then_some(run);
                crate::tooltip::tooltip(response, &hint, run).clicked()
            })
            .inner;
        pressed && can
    }
}

fn paint_touch(
    ui: &Ui,
    response: &egui::Response,
    open: bool,
    corners: CornerRadius,
    below: Color32,
) {
    let p = pal();
    let fill = if open || response.is_pointer_button_down_on() {
        p.active
    } else if response.hovered() && ui.is_enabled() {
        below.lerp_to_gamma(p.ink, 0.09)
    } else {
        return;
    };
    ui.painter().rect_filled(response.rect, corners, fill);
}

/// What is said about a run in the menu, below its name.
fn run_line(tab: &Tab, place: &str) -> String {
    let tests = tab.tests.as_ref().map(|tests| {
        let (done, all) = tests.list.progress();
        let text = tests_text(done, all);
        t!("titlebar.run.tests_done", tests = text).into_owned()
    });
    let state = match tab.console.state() {
        State::Stopping => Some(t!("dock.run.stopping").into_owned()),
        State::Passed => Some(t!("dock.run.passed").into_owned()),
        State::Failed => Some(t!("dock.run.failed").into_owned()),
        State::Stopped => Some(t!("dock.run.stopped").into_owned()),
        State::Running => None,
    };
    let first = state.or(tests).unwrap_or_else(|| place.to_owned());
    let time = tab.console.time().map(clock);
    let parts: Vec<_> = std::iter::once(first).chain(time).collect();
    parts.join(" · ")
}

impl App {
    /// What the control shows of the chosen configuration.
    pub(super) fn chosen_run(&self) -> Chosen {
        let going = self.execution.runs.going().count();
        let mut chosen = Chosen {
            name: None,
            place: self.run_place(None),
            outcome: Outcome::None,
            time: None,
            others: going,
            several: false,
        };
        let Some((workspace, config)) = self
            .workspace
            .as_ref()
            .and_then(|workspace| Some((workspace, workspace.runs.get(self.task)?)))
        else {
            return chosen;
        };
        chosen.name = Some(config.name.clone());
        chosen.place = self.run_place(config.target.as_deref());
        chosen.several = config.allow_several;
        let key = Key::Config(runs::Chosen::of(config));
        let own = self.execution.runs.going_of(&key, &workspace.runs).len();
        chosen.others = going - own;
        let tab = self.execution.runs.latest(&key, &workspace.runs);
        if let Some(tab) = tab {
            chosen.time = tab.console.time();
            chosen.outcome = self.outcome(tab);
        }
        // The loop has no run yet while the first one waits for another to end.
        if let Some(fix) = self
            .fix
            .as_ref()
            .filter(|fix| fix.attempt > 0 && tab.is_some_and(|tab| fix.run == Some(tab.id)))
        {
            chosen.outcome = Outcome::Fixing(fix.attempt);
        }
        chosen
    }

    fn outcome(&self, tab: &Tab) -> Outcome {
        let list = tab.tests.as_ref().map(|tests| &tests.list);
        match tab.console.state() {
            State::Running => Outcome::Running(list.map(crate::testing::List::progress)),
            State::Stopping => Outcome::Stopping,
            State::Passed => {
                let passed = list.map(|list| list.counts().0);
                Outcome::Passed(passed.filter(|count| *count > 0))
            }
            State::Failed => {
                let failed = list.map(|list| list.counts().1);
                let free = self.agent_job.is_none()
                    && self.fix.is_none()
                    && self.execution.runs.coming_fix().is_none();
                Outcome::Failed {
                    tests: failed.filter(|count| *count > 0),
                    fixable: (free && tab.console.blames_project()).then_some(tab.id),
                }
            }
            State::Stopped => Outcome::Stopped,
        }
    }

    /// The name of a run target, or that it is this computer.
    fn run_place(&self, target: Option<&str>) -> String {
        let Some(id) = target else {
            return t!("titlebar.run.here").into_owned();
        };
        let known = self.run_targets.iter().find(|known| known.saved.id == id);
        known.map_or_else(
            || t!("titlebar.run.no_target").into_owned(),
            |known| known.saved.name.clone(),
        )
    }

    /// The same with the kind of the target, where there is room.
    fn run_place_with_kind(&self, target: Option<&str>) -> String {
        let place = self.run_place(target);
        let known = self
            .run_targets
            .iter()
            .find(|known| Some(known.saved.id.as_str()) == target);
        match known.map(|known| known.saved.kind_name.as_str()) {
            Some(kind) if !kind.is_empty() && kind != place => format!("{place} · {kind}"),
            _ => place,
        }
    }

    pub(super) fn run_menu(&self, ui: &mut Ui) -> Option<Action> {
        let workspace = self.workspace.as_ref()?;
        let mut action = None;
        let going = self.runs_of_menu(ui);
        if !going.is_empty() {
            menu::caption(ui, &t!("titlebar.run.going"));
            for tab in going {
                action = self.going_row(ui, tab).or(action);
            }
            menu::separator(ui);
        }
        let script = self.active.and_then(|index| self.tabs.get(index));
        if let Some((tab, config)) =
            script.and_then(|tab| Some((tab, runs::script(&tab.relative)?)))
        {
            let saved = !tab.dirty() && !tab.saving();
            let label = t!("titlebar.run.file", file = config.name);
            let row = |ui: &mut Ui| {
                let row = Row::new(&label).lead(Part::Icon(MenuIcon::Play, pal().green));
                row.show(ui)
            };
            let (response, pressed) = ui.add_enabled_ui(saved, row).inner;
            if !saved {
                response.on_disabled_hover_text(t!("titlebar.run.save_first"));
            } else if pressed.is_some() {
                action = Some(Action::Run(RunTarget::ActiveFile));
            }
            menu::separator(ui);
        }
        if !workspace.runs.is_empty() {
            egui::ScrollArea::vertical()
                .max_height(MENU_HEIGHT)
                .show(ui, |ui| {
                    let picked = self.configurations(ui, &workspace.runs);
                    if picked.is_some() {
                        action = picked;
                    }
                });
            menu::separator(ui);
            let tries = t!("titlebar.run.fix_tries", max = crate::agent::ATTEMPTS);
            let fix = t!("titlebar.run.fix");
            let row = Row::new(&fix)
                .lead(Part::Icon(MenuIcon::Agent, pal().accent))
                .end(&tries);
            let (response, pressed) = row.show(ui);
            response.on_hover_text(t!("titlebar.run.fix_tooltip"));
            if pressed.is_some() {
                action = Some(Action::RunAndFix);
            }
        }
        let edit = t!("titlebar.run.edit");
        if Row::new(&edit).icon(MenuIcon::Pencil).show(ui).1.is_some() {
            action = Some(Action::EditRuns);
        }
        menu::separator(ui);
        for (label, icon, dock) in [
            (
                t!("sidebar.action.tests"),
                MenuIcon::CircleCheck,
                Dock::Tests,
            ),
            (
                t!("sidebar.action.debugger"),
                MenuIcon::PlayInBackground,
                Dock::Debug,
            ),
        ] {
            if Row::new(&label).icon(icon).show(ui).1.is_some() {
                action = Some(Action::ShowPanel(dock));
            }
        }
        action
    }

    /// The runs that went when the menu was opened. One that ends keeps its row until the menu
    /// closes: without it the rows below would move under the pointer, and a click could start
    /// another configuration.
    fn runs_of_menu(&self, ui: &Ui) -> Vec<&Tab> {
        let runs = &self.execution.runs;
        let key = ui.scope_id().with("runs-of-menu");
        let pass = ui.ctx().cumulative_pass_nr();
        let kept = ui.data(|data| data.get_temp::<(u64, Vec<RunId>)>(key));
        // It was not drawn in the last frame, so it was closed since.
        let kept = kept.filter(|(last, _)| pass <= last + 1);
        let shown = kept.map_or_else(|| runs.going().map(|tab| tab.id).collect(), |(_, ids)| ids);
        let tabs = shown.iter().filter_map(|id| runs.tab(*id)).collect();
        ui.data_mut(|data| data.insert_temp(key, (pass, shown)));
        tabs
    }

    fn going_row(&self, ui: &mut Ui, tab: &Tab) -> Option<Action> {
        let title = tab.title();
        let line = run_line(
            tab,
            &self.run_place_with_kind(tab.what.config.target.as_deref()),
        );
        let progress = tab.tests.as_ref().and_then(|tests| {
            let (done, all) = tests.list.progress();
            all.filter(|all| *all > 0)
                .map(|all| done as f32 / all as f32)
        });
        let lead = match (tab.console.state(), progress) {
            (State::Passed, _) => Part::Icon(MenuIcon::Check, pal().green),
            (State::Failed, _) => Part::Icon(MenuIcon::X, pal().error),
            (State::Stopped, _) => Part::Icon(MenuIcon::Stop, pal().muted),
            (_, Some(progress)) => Part::Ring(Some(progress), pal().green),
            (_, None) => Part::Dot(pal().green, 8.0),
        };
        let stop = IconButton::stop(t!("dock.run.stop", name = title));
        let output = t!("titlebar.run.output", name = title);
        let (_, pressed) = Row::new(&title)
            .about(tab.id)
            .lead(lead)
            .strong()
            .below(&line)
            .name(output.clone())
            .button(IconButton::new(MenuIcon::OpenElsewhere, output))
            .button(stop.enabled(tab.console.is_active()))
            .show(ui);
        Some(match pressed? {
            Pressed::Row | Pressed::Button(0) => Action::ShowRun(tab.id),
            Pressed::Button(_) => Action::StopRun(tab.id),
        })
    }

    /// The configurations: those that the person saved, then what the project has.
    fn configurations(&self, ui: &mut Ui, list: &[RunConfig]) -> Option<Action> {
        let own = self
            .workspace
            .as_ref()
            .map_or(0, |workspace| workspace.settings.run_configurations.len());
        let mut action = None;
        for (index, config) in list.iter().enumerate() {
            if index == 0 {
                menu::caption(ui, &t!("titlebar.run.configurations"));
            }
            if index == own && own > 0 {
                menu::separator(ui);
                menu::caption(ui, &t!("titlebar.run.detected"));
            }
            let chosen = index == self.task;
            let place = self.run_place_with_kind(config.target.as_deref());
            let key = Key::Config(runs::Chosen::of(config));
            let goes = !self.execution.runs.going_of(&key, list).is_empty();
            let command = format!("{} {}", config.program, config.args);
            let running = t!("dock.run.running");
            let chosen_as = runs::Chosen::of(config);
            let mut row = Row::new(&config.name)
                .about((chosen_as.name, chosen_as.detected))
                .strong()
                .note(&place)
                .selected(chosen);
            if chosen {
                row = row.lead(Part::Icon(MenuIcon::Check, pal().active_ink));
            }
            if goes {
                row = row.end(&running);
            } else if chosen {
                row = row.command(command.trim());
            }
            if !goes || config.allow_several {
                let once = t!("titlebar.run.once", name = config.name);
                row = row.button(IconButton::run(once));
            }
            let (response, pressed) = row.show(ui);
            response.on_hover_text(command.trim());
            match pressed {
                Some(Pressed::Row) => action = Some(Action::Select(index)),
                Some(Pressed::Button(_)) => {
                    action = Some(Action::Run(RunTarget::Configured(index)));
                }
                None => {}
            }
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(outcome: Outcome) -> Chosen {
        Chosen {
            name: Some("cargo test".into()),
            place: "local".into(),
            outcome,
            time: Some(Duration::from_millis(12_300)),
            others: 0,
            several: false,
        }
    }

    #[test]
    fn a_clock_has_hours_only_when_needed() {
        assert_eq!(clock(Duration::from_secs(12)), "0:12");
        assert_eq!(clock(Duration::from_secs(724)), "12:04");
        assert_eq!(clock(Duration::from_secs(3_725)), "1:02:05");
    }

    #[test]
    fn a_run_says_how_far_it_is_and_what_became_of_it() {
        let text = |outcome, detail| chosen(outcome).texts(detail);
        let running = Outcome::Running(Some((128, Some(214))));
        assert_eq!(
            text(running.clone(), Detail::Full),
            (Some("128 of 214".into()), Some("0:12".into()))
        );
        assert_eq!(text(running, Detail::Short), (None, Some("0:12".into())));
        assert_eq!(
            text(Outcome::Passed(Some(214)), Detail::Full).0.as_deref(),
            Some("214 tests · 12.3 s")
        );
        let failed = Outcome::Failed {
            tests: Some(2),
            fixable: None,
        };
        assert_eq!(
            text(failed.clone(), Detail::Short).0.as_deref(),
            Some("2 failed")
        );
        assert_eq!(text(failed, Detail::Least), (None, None));
        assert_eq!(
            text(Outcome::None, Detail::Full).0.as_deref(),
            Some("local")
        );
    }

    #[test]
    fn progress_needs_the_number_of_all_tests() {
        let progress = |done, all| chosen(Outcome::Running(Some((done, all)))).progress();
        assert_eq!(progress(1, None), None);
        assert_eq!(progress(0, Some(0)), None);
        assert_eq!(progress(1, Some(4)), Some(0.25));
    }
}
