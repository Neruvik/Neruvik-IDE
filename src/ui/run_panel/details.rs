//! The chosen thing to run: its state and what can be done, and below that its output, or, when
//! there is none, what it would do.

use super::items::{Item, Place};
use super::list::{entries, start};
use super::{Act, BUTTONS, RunId, State, buttons_row};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, IconButton};
use crate::card::Card;
use crate::history::{ago, now};
use crate::link::Link as LinkText;
use crate::runs::{Outcome, Past, usual};
use crate::testing::Page;
use crate::theme::{radius, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::results::{run_time, whole_time};
use crate::{App, Context, RichText, Ui, make, menu, pal};
use egui::{Label, Rect, Role, Sense, WidgetInfo, pos2, vec2};

/// In a narrower panel the buttons are below the name, and the last runs below the commands.
const ROOMY: f32 = 480.0;
/// The size of a column of the last runs, and the space after it.
const BAR: egui::Vec2 = vec2(12.0, 70.0);
const BAR_GAP: f32 = 6.0;
/// The room at the sides.
const MARGIN: egui::Margin = egui::Margin {
    left: 20,
    right: 16,
    top: 12,
    bottom: 12,
};

impl App {
    pub(super) fn run_details(&mut self, ui: &mut Ui, item: &Item, ctx: &Context) -> Option<Act> {
        let margin = if item.tests {
            egui::Margin {
                bottom: 6,
                ..MARGIN
            }
        } else {
            MARGIN
        };
        let mut act = None;
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            ui.spacing_mut().interact_size.y = 18.0;
            act = self.run_head(ui, item);
            if !item.tests {
                let below = match item.run {
                    Some(_) => self.run_output(ui, item),
                    None => self.run_plan(ui, item),
                };
                act = below.or(act.take());
            }
        });
        if item.tests {
            act = self.run_with_tests(ui, item, ctx).or(act);
        }
        act
    }

    /// The name with the state, what it is, and what can be done with it.
    fn run_head(&mut self, ui: &mut Ui, item: &Item) -> Option<Act> {
        let roomy = ui.available_width() >= ROOMY;
        let mut act = None;
        let size = vec2(ui.available_width(), BUTTONS);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            if roomy {
                act = self.run_buttons(ui, item, true);
            } else {
                act = more(ui, item);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let state = self.run_state(item).map(|badge| badge.width(ui));
                let room = state.map_or(0.0, |width| width + 12.0);
                let name = RichText::new(&item.name).monospace().size(text::HEADING);
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - room).max(40.0));
                    ui.add(Label::new(name.color(pal().ink)).truncate());
                });
                ui.add_space(4.0);
                if let Some(badge) = self.run_state(item) {
                    ui.add(badge);
                }
            });
        });
        // The results of tests need the room, and the list says the same.
        if item.tests && ui.available_height() < super::LOW {
            return act;
        }
        ui.horizontal(|ui| {
            ui.set_height(18.0);
            let link = match item.place {
                Place::Makefile(line) => Some(format!("Makefile:{}", line + 1)),
                Place::Configuration(_) => Some(t!("run_panel.edit").into_owned()),
                Place::Gone => None,
            };
            let room = link
                .as_ref()
                .map_or(0.0, |link| 14.0 + 8.0 * link.len() as f32);
            if !item.about.is_empty() {
                let about = RichText::new(&item.about).size(text::SMALL);
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - room).max(40.0));
                    ui.add(Label::new(about.color(pal().muted)).truncate());
                });
                ui.add_space(4.0);
            }
            if let Some(link) = link {
                let mut text = LinkText::new(link);
                if matches!(item.place, Place::Makefile(_)) {
                    text = text.code();
                }
                if ui.add(text).clicked() {
                    act = match item.place {
                        Place::Makefile(line) => Some(Act::Definition(line)),
                        Place::Configuration(at) => Some(Act::Configure(Some(at))),
                        Place::Gone => None,
                    };
                }
            }
        });
        if !roomy {
            buttons_row(ui, |ui| {
                act = self.run_buttons(ui, item, false).or(act.take());
            });
        }
        act
    }

    /// The state in words, such as "Running 12 s", "Passed 5 minutes ago" or "Failed in lint".
    fn run_state(&self, item: &Item) -> Option<Badge> {
        let state = item.outcome()?;
        let name = match state {
            State::Running => t!("run_panel.state.running"),
            State::Stopping if item.restarts => t!("run_panel.state.restarting"),
            State::Stopping => t!("run_panel.state.stopping"),
            State::Passed => t!("run_panel.state.passed"),
            State::Failed => t!("run_panel.state.failed"),
            State::Stopped => t!("run_panel.state.stopped"),
        };
        let name = name.into_owned();
        let when = || Some(ago(item.past.last()?.at, now()));
        let more = match state {
            State::Running | State::Stopping => item.time.map(whole_time),
            State::Failed => {
                let said = self.run_panel.said.as_ref();
                let said = said.filter(|said| Some(said.run) == item.run);
                let stopped = said.and_then(|said| said.stopped.as_ref());
                let stopped = stopped.filter(|(target, _)| *target != item.name);
                if let Some((target, _)) = stopped {
                    let text = t!("run_panel.failed_in", target = target);
                    return Some(Badge::new(text, Tone::Error));
                }
                when()
            }
            State::Passed | State::Stopped => when(),
        };
        let tone = match state {
            State::Running => Tone::Accent,
            State::Stopping => Tone::Warning,
            State::Passed => Tone::Success,
            State::Failed => Tone::Error,
            State::Stopped => Tone::Neutral,
        };
        let text = [Some(name), more].into_iter().flatten();
        Some(Badge::new(text.collect::<Vec<_>>().join(" "), tone))
    }

    /// From the main one: what can be done now. `at_end` when they are laid out from the right.
    fn run_buttons(&self, ui: &mut Ui, item: &Item, at_end: bool) -> Option<Act> {
        let mut act = None;
        let name = &item.name;
        let failed = item.state == Some(State::Failed);
        let mut more_act = None;
        // The bar of the results has the buttons for the run of the tests.
        if at_end && item.run.is_some() {
            more_act = more(ui, item);
        }
        if !item.tests {
            let free = !item.fixed && item.state != Some(State::Stopping);
            let again = if item.goes() {
                ActionButton::secondary(t!("run_panel.restart")).icon(MenuIcon::Again)
            } else if item.state.is_some() {
                ActionButton::primary(t!("run_panel.again")).icon(MenuIcon::Again)
            } else {
                ActionButton::primary(t!("run_panel.run")).icon(MenuIcon::Play)
            };
            let label = if item.state.is_some() {
                t!("dock.run.again", name = name)
            } else {
                t!("run_panel.run_name", name = name)
            };
            let again = again.name(label).toolbar();
            let again = again.enabled(free);
            let stop = ActionButton::danger_outlined(t!("common.stop")).icon(MenuIcon::Stop);
            let stop = stop.name(t!("dock.run.stop", name = name)).toolbar();
            let stop = stop.enabled(item.state == Some(State::Running) || item.restarts);
            let stops = item.run.filter(|_| item.goes());
            let stop = stops.map(|run| (run, stop));
            // Stop is the last one for the eye in both layouts.
            let (first, last) = if at_end { (stop, None) } else { (None, stop) };
            let press = |ui: &mut Ui, stop: Option<(RunId, ActionButton)>| {
                let (run, button) = stop?;
                ui.add(button).clicked().then_some(Act::Stop(run))
            };
            act = press(ui, first);
            if ui.add(again).clicked() {
                act = start(item);
            }
            act = press(ui, last).or(act);
        }
        let blames = item.run.and_then(|run| self.execution.runs.tab(run));
        let blames = blames.is_some_and(|tab| tab.console.blames_project());
        if let Some(run) = item.run.filter(|_| failed && blames && !item.fixed)
            && self.no_results().is_none()
        {
            let free = self.agent_job.is_none()
                && self.fix.is_none()
                && self.execution.runs.coming_fix().is_none();
            let fix = ActionButton::secondary(t!("agent.fix.button"));
            let fix = fix.icon(MenuIcon::Sparkles).enabled(free).toolbar();
            let hint = t!("agent.fix.button.tooltip");
            if ui.add(fix).on_hover_text(hint).clicked() {
                act = Some(Act::Fix(run));
            }
        }
        if at_end && item.run.is_none() {
            more_act = more(ui, item);
            if item.place != Place::Gone {
                let pinned = item.pinned.is_some();
                let label = if pinned {
                    t!("run_panel.unpin")
                } else {
                    t!("run_panel.pin")
                };
                let pin = IconButton::new(MenuIcon::Pin, label).selected(pinned);
                if ui.add(pin).clicked() {
                    act = Some(Act::Pin(item.id.clone()));
                }
            }
        }
        act.or(more_act)
    }

    /// What a run said, and what it wrote.
    fn run_output(&mut self, ui: &mut Ui, item: &Item) -> Option<Act> {
        let mut act = None;
        self.fix_bar(ui);
        ui.add_space(4.0);
        let said = self.run_panel.said.as_ref();
        let said = said.filter(|said| Some(said.run) == item.run);
        if let Some(said) = said {
            if item.state == Some(State::Failed)
                && let Some((target, code)) = &said.stopped
            {
                let order = make::order(self.make.as_deref().unwrap_or_default(), &item.name);
                if order.len() > 1 {
                    act = self.run_order(ui, item, &order, Some((target, *code)));
                }
            }
            if let Some(problem) = &said.problem {
                let place = format!("{}:{}", problem.link.file, problem.link.line);
                let show = ActionButton::secondary(t!("run_panel.show_code"));
                if notice(ui, true, (&problem.message, &place), show) {
                    act = Some(Act::Link(problem.link.clone()));
                }
            }
            if item.goes()
                && let Some(address) = &said.address
            {
                let open = ActionButton::secondary(t!("run_panel.open"));
                let open = open.icon(MenuIcon::OpenElsewhere);
                if notice(ui, false, (&t!("run_panel.address"), address), open) {
                    act = Some(Act::Browse(address.clone()));
                }
            }
        }
        ui.add_space(2.0);
        let frame = egui::Frame::new()
            .stroke(egui::Stroke::new(1.0_f32, pal().line))
            .corner_radius(radius::CONTROL)
            .inner_margin(10.0);
        let link = frame.show(ui, |ui| self.run_text(ui)).inner;
        link.map(Act::Link).or(act)
    }

    /// The results of tests, with one bar for them and for the output.
    fn run_with_tests(&mut self, ui: &mut Ui, item: &Item, ctx: &Context) -> Option<Act> {
        // Its view is of the run that is shown.
        if let Some(run) = item.run {
            self.execution.runs.show(run);
        }
        if self.run_results(ui, ctx) == Some(Page::Tests) {
            return None;
        }
        let margin = egui::Margin::symmetric(16, 6);
        let link = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            match self.no_results() {
                Some(text) => self.no_results_bar(ui, &text, ctx),
                None => self.fix_bar(ui),
            }
            self.run_text(ui)
        });
        link.inner.map(Act::Link)
    }

    /// What it would do: the targets before it, its commands and the last runs.
    fn run_plan(&self, ui: &mut Ui, item: &Item) -> Option<Act> {
        let roomy = ui.available_width() >= ROOMY;
        let mut act = None;
        ui.add_space(8.0);
        let area = egui::ScrollArea::vertical().id_salt("run-plan");
        area.auto_shrink([false, false]).show(ui, |ui| {
            let runs = BAR.x * 8.0 + BAR_GAP * 7.0;
            let past = roomy && !item.past.is_empty();
            let right = if past { runs + 32.0 } else { 0.0 };
            let top = ui.cursor().min;
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width() - right);
                act = self.run_commands(ui, item);
            });
            if past {
                let left = ui.max_rect().right() - runs;
                let place = Rect::from_min_size(pos2(left, top.y), vec2(runs, 130.0));
                let mut side = ui.new_child(egui::UiBuilder::new().max_rect(place));
                past_runs(&mut side, &item.past);
            } else if !item.past.is_empty() {
                ui.add_space(12.0);
                past_runs(ui, &item.past);
            }
            if ui.available_height() > 32.0 {
                ui.add_space(ui.available_height() - 24.0);
                let keys = RichText::new(t!("run_panel.keys")).size(text::SMALL);
                ui.add(Label::new(keys.color(pal().muted)).truncate());
            }
        });
        act
    }

    fn run_commands(&self, ui: &mut Ui, item: &Item) -> Option<Act> {
        let targets = self.make.as_deref().unwrap_or_default();
        let order = make::order(targets, &item.name);
        let mut act = None;
        let commands = if let Place::Makefile(_) = item.place {
            if order.len() > 1 {
                heading(ui, &t!("run_panel.order"));
                act = self.run_order(ui, item, &order, None);
                ui.add_space(12.0);
            }
            let target = targets.iter().find(|target| target.name == item.name);
            target.map_or_default(|target| target.recipe.join("\n"))
        } else {
            let before = item.config.before.trim();
            let lines = [before, &item.command];
            let lines = lines.into_iter().filter(|line| !line.is_empty());
            lines.collect::<Vec<_>>().join("\n")
        };
        heading(ui, &t!("run_panel.commands"));
        if commands.is_empty() {
            let none = RichText::new(t!("run_panel.no_commands")).size(text::SMALL);
            ui.label(none.color(pal().muted));
        } else {
            Card::new().dense().show(ui, |ui| {
                let code = RichText::new(commands).monospace().color(pal().ink);
                ui.add(Label::new(code).wrap().selectable(true));
            });
        }
        act
    }

    /// The targets in the order in which make runs them, up to the chosen one. After a failure
    /// the one that stopped it is marked.
    fn run_order(
        &self,
        ui: &mut Ui,
        item: &Item,
        order: &[String],
        stopped: Option<(&String, Option<i32>)>,
    ) -> Option<Act> {
        let mut act = None;
        let failed = stopped.map(|(target, _)| target);
        let failed_at = order.iter().position(|name| Some(name) == failed);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (at, name) in order.iter().enumerate() {
                if at > 0 {
                    let size = vec2(14.0, 24.0);
                    let (place, _) = ui.allocate_exact_size(size, Sense::hover());
                    let icon = Rect::from_center_size(place.center(), vec2(14.0, 14.0));
                    crate::ui::menu_icons::paint(ui, icon, MenuIcon::ArrowRight, pal().muted);
                }
                let look = match failed_at {
                    Some(stop) if at == stop => Step::Failed,
                    Some(stop) if at > stop => Step::Skipped,
                    None if *name == item.name => Step::Chosen,
                    _ => Step::Plain,
                };
                if step(ui, name, look) {
                    act = Some(Act::Choose(crate::execution::Key::Make(name.clone()), None));
                }
            }
            if let Some((target, Some(code))) = stopped {
                let text = t!("run_panel.exit_code", target = target, code = code);
                ui.add_space(6.0);
                ui.label(RichText::new(text).size(text::SMALL).color(pal().muted));
            }
        });
        act.map(|act| match act {
            Act::Choose(key, _) => {
                let list = self.workspace.as_ref().map_or(&[][..], |it| &it.runs);
                let run = self.execution.runs.first(&key, list).map(|tab| tab.id);
                Act::Choose(key, run)
            }
            act => act,
        })
    }
}

/// What the output says, in one line on a color: a text, where it leads, and a button that goes
/// there. True when either was pressed.
fn notice(ui: &mut Ui, problem: bool, (title, place): (&str, &str), button: ActionButton) -> bool {
    let color = if problem { pal().error } else { pal().green };
    let fill = pal().base.lerp_to_gamma(color, 0.09);
    let frame = egui::Frame::new()
        .fill(fill)
        .corner_radius(radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(10, 4));
    let mut pressed = false;
    let draw = |ui: &mut Ui| {
        let size = vec2(ui.available_width(), crate::theme::control::ROW);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            pressed = ui.add(button.row()).clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let size = vec2(16.0, 16.0);
                let (at, _) = ui.allocate_exact_size(size, Sense::hover());
                let icon = if problem {
                    MenuIcon::CircleX
                } else {
                    MenuIcon::CircleCheck
                };
                crate::ui::menu_icons::paint(ui, at, icon, color);
                let link = 8.0 * place.len() as f32;
                ui.scope(|ui| {
                    let room = ui.available_width();
                    ui.set_max_width((room - link).max(room * 0.4));
                    let format = text::weighted(text::BODY, text::MEDIUM, pal().ink);
                    let job = egui::text::LayoutJob::single_section(title.to_owned(), format);
                    ui.add(Label::new(job).truncate()).on_hover_text(title);
                });
                pressed |= ui.add(LinkText::new(place).code()).clicked();
            });
        });
    };
    frame.show(ui, draw);
    pressed
}

/// "…" with the menu of the row.
fn more(ui: &mut Ui, item: &Item) -> Option<Act> {
    let mut act = None;
    let button = ui.add(IconButton::new(MenuIcon::Dots, t!("run_panel.more")));
    menu::below(&button).show(|ui| act = entries(ui, item));
    act
}

fn heading(ui: &mut Ui, title: &str) {
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().muted);
    let job = egui::text::LayoutJob::single_section(title.to_uppercase(), format);
    let label = ui.add(Label::new(job).selectable(false));
    label.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
    ui.add_space(2.0);
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Plain,
    Chosen,
    Failed,
    /// It did not run, because one before it failed.
    Skipped,
}

/// A target in the order; true when it was pressed.
fn step(ui: &mut Ui, name: &str, look: Step) -> bool {
    let (line, ink) = match look {
        Step::Plain => (pal().line, pal().ink),
        Step::Chosen => (pal().accent, pal().ink),
        Step::Failed => (pal().error, pal().error),
        Step::Skipped => (pal().line, pal().muted),
    };
    let font = egui::FontId::monospace(text::SMALL);
    let galley = ui.painter().layout_no_wrap(name.to_owned(), font, ink);
    let icon = if look == Step::Failed { 20.0 } else { 0.0 };
    let size = vec2(galley.size().x + icon + 20.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let spoken = if look == Step::Failed {
        t!("run_panel.failed_in", target = name).into_owned()
    } else {
        name.to_owned()
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
    let fill = if response.hovered() {
        pal().hover
    } else {
        pal().card
    };
    let stroke = egui::Stroke::new(1.0_f32, line);
    ui.painter()
        .rect(rect, radius::SMALL, fill, stroke, egui::StrokeKind::Inside);
    if look == Step::Failed {
        let place =
            Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(14.0, 14.0));
        crate::ui::menu_icons::paint(ui, place, MenuIcon::CircleX, ink);
    }
    crate::ui::parts::paint_text(ui, &galley, rect.left() + 10.0 + icon, rect.center().y);
    crate::button::focus_ring_in(ui, &response, rect, radius::SMALL);
    response.clicked()
}

/// The last runs as columns: the height is the time, the color how it ended.
fn past_runs(ui: &mut Ui, past: &[Past]) {
    heading(ui, &t!("run_panel.past"));
    let count = past.len();
    let size = vec2(
        BAR.x * count as f32 + BAR_GAP * (count.max(1) - 1) as f32,
        BAR.y,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let longest = past.iter().map(|past| past.ms).max().unwrap_or(1).max(1);
    for (at, run) in past.iter().enumerate() {
        let left = rect.left() + at as f32 * (BAR.x + BAR_GAP);
        let share = (run.ms as f32 / longest as f32).max(0.08);
        let top = rect.bottom() - BAR.y * share;
        let color = match run.outcome {
            Outcome::Passed => pal().green,
            Outcome::Failed => pal().error,
            Outcome::Stopped => pal().muted,
        };
        let color = if at + 1 == count {
            color
        } else {
            color.gamma_multiply(0.4)
        };
        let column = Rect::from_min_max(pos2(left, top), pos2(left + BAR.x, rect.bottom()));
        ui.painter().rect_filled(column, 2.0, color);
        let whole = column.with_min_y(rect.top());
        let response = ui.interact(whole, ui.scope_id().with(("past", at)), Sense::hover());
        let state = match run.outcome {
            Outcome::Passed => t!("dock.run.passed"),
            Outcome::Failed => t!("dock.run.failed"),
            Outcome::Stopped => t!("dock.run.stopped"),
        };
        let text = format!(
            "{state} · {} · {}",
            run_time(run.took()),
            ago(run.at, now())
        );
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &text));
        response.on_hover_text(text);
    }
    ui.add_space(4.0);
    if let Some(usual) = usual(past) {
        let text = t!("run_panel.usual", time = run_time(usual));
        ui.label(RichText::new(text).size(text::SMALL).color(pal().ink));
    }
    let failed = past.iter().filter(|past| past.outcome == Outcome::Failed);
    let runs = crate::i18n::plural("run_panel.runs", count);
    let text = t!("run_panel.failures", failed = failed.count(), runs = runs);
    ui.label(RichText::new(text).size(text::SMALL).color(pal().muted));
}
