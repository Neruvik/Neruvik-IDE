//! What is known about the chosen test: why it failed, the values that differ, the places in the
//! code and its output.

use super::super::dock::{linked_row, text_rows};
use super::marks;
use super::tree::Key;
use super::{Act, Facts, fold, test_time};
use crate::http::history::{Hunk, diff_lines};
use crate::output_links::Links;
use crate::testing::failure::{self, Kind, Part};
use crate::testing::{Case, Pick, Runner, Status};
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{RichText, Ui, pal};
use egui::{Align, FontId, Layout, Role, WidgetInfo, vec2};
use std::collections::HashSet;

/// More lines of a message than a person reads. The rest can be copied.
const MOST_LINES: usize = 300;
/// The buttons have no texts in a narrower place.
const ROOMY: f32 = 560.0;

/// A part that can be hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Fold {
    /// Calls inside installed packages, by their number.
    Calls(usize),
    Code,
    Output,
}

/// The parts for one test, as they were read.
#[derive(Default)]
pub(super) struct Details {
    about: Option<(Key, Status, usize)>,
    parts: Vec<Part>,
    /// Folds that the person changed from how they are at first.
    changed: HashSet<Fold>,
}

/// The calls, with those in packages put together.
#[derive(Debug, PartialEq)]
enum Calls<'p> {
    Own(&'p str),
    Installed(&'p [String]),
}

fn calls(trace: &[String]) -> Vec<Calls<'_>> {
    let installed = failure::installed(trace);
    let mut calls = Vec::new();
    let mut at = 0;
    while at < trace.len() {
        let count = installed[at..].iter().take_while(|hidden| **hidden).count();
        if count == 0 {
            calls.push(Calls::Own(&trace[at]));
            at += 1;
        } else {
            calls.push(Calls::Installed(&trace[at..at + count]));
            at += count;
        }
    }
    calls
}

/// The class of what was thrown, in `LogicException: You cannot …`.
fn thrown(line: &str) -> Option<(&str, &str)> {
    let (class, message) = line.split_once(": ")?;
    let named = class
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\' | '.'));
    let is_class = ["Exception", "Error", "Warning"]
        .iter()
        .any(|end| class.ends_with(end));
    (named && is_class).then_some((class, message))
}

impl Details {
    /// Draws the chosen test, or one of its data sets.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        case: &Case,
        set: Option<usize>,
        links: Option<&mut Links>,
        facts: &Facts,
    ) -> Option<Act> {
        let set = set.and_then(|set| case.sets.get(set));
        let (status, output, time) = match set {
            Some(set) => (set.status, set.output.as_str(), set.time),
            None => (case.status, case.output.as_str(), case.time),
        };
        let key: Key = (case.id.clone(), set.map(|set| set.label.clone()));
        if self.about.as_ref().is_none_or(|about| about.0 != key) {
            self.changed.clear();
        }
        let about = (key.clone(), status, output.len());
        if self.about.as_ref() != Some(&about) {
            self.parts = failure::explain(facts.runner, status, output);
            self.about = Some(about);
        }
        let act = heading(ui, case, &key, (status, time), facts);
        let kit = facts.runner.kit();
        let suite = case.suite().map(|suite| kit.suite_label(suite));
        let place = [Some(case.group().to_owned()), suite];
        let place: Vec<_> = place
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        let font = FontId::monospace(text::SMALL);
        let place = RichText::new(place.join(" · "))
            .font(font)
            .color(pal().muted);
        ui.add(egui::Label::new(place).truncate());
        ui.add_space(6.0);
        let width = ui.available_width() - 12.0;
        egui::ScrollArea::both()
            .id_salt(("result-details", &key))
            .auto_shrink([false, false])
            .show(ui, |ui| self.parts(ui, width, (&key, status), links, facts))
            .inner
            .or(act)
    }

    fn parts(
        &mut self,
        ui: &mut Ui,
        width: f32,
        (key, status): (&Key, Status),
        mut links: Option<&mut Links>,
        facts: &Facts,
    ) -> Option<Act> {
        let small = FontId::monospace(text::SMALL);
        let styles = &mut ui.style_mut().text_styles;
        styles.insert(egui::TextStyle::Monospace, small);
        ui.spacing_mut().item_spacing.y = 4.0;
        let mut act = None;
        let part = |kind: Kind| {
            let part = self.parts.iter().find(|part| part.kind == kind);
            part.map_or(&[][..], |part| part.lines.as_slice())
        };
        // Cargo tells why a test failed only at the end of its program.
        if status.is_failure() && self.parts.is_empty() && facts.running {
            boxed(ui, width, |ui| {
                ui.horizontal(|ui| {
                    marks::show(ui, Status::Running);
                    let text = if facts.runner == Runner::Cargo {
                        t!("results.details.later_cargo")
                    } else {
                        t!("results.details.later")
                    };
                    ui.label(RichText::new(text).color(pal().muted));
                });
            });
            return None;
        }
        let silent = match status {
            Status::Running => Some(t!("results.details.running")),
            Status::Unknown => Some(t!("results.details.not_run")),
            // Such as cargo when it was stopped.
            _ if status.is_failure() => Some(t!("results.details.untold")),
            _ => None,
        };
        if let Some(text) = silent.filter(|_| self.parts.is_empty()) {
            ui.label(RichText::new(text).color(pal().muted));
            return None;
        }
        let shown = message(ui, width, part(Kind::Message), links.as_deref_mut());
        act = shown.or(act);
        let pairs = [
            (
                Kind::Expected,
                t!("results.part.expected"),
                Kind::Actual,
                t!("results.part.actual"),
            ),
            (
                Kind::Left,
                t!("results.part.left"),
                Kind::Right,
                t!("results.part.right"),
            ),
        ];
        for (one, name, two, other) in pairs {
            let (old, new) = (part(one), part(two));
            if !old.is_empty() || !new.is_empty() {
                difference(ui, width, (&name, old), (&other, new));
            }
        }
        let mut toggled = None;
        let is_open = |fold: Fold, at_first: bool| at_first != self.changed.contains(&fold);
        let trace = part(Kind::Trace);
        if !trace.is_empty() {
            title(ui, &t!("results.part.trace"));
            let mut number = 0;
            for call in calls(trace) {
                match call {
                    Calls::Own(line) => {
                        act = code_line(ui, (key, line), links.as_deref_mut()).or(act);
                    }
                    Calls::Installed(lines) => {
                        let open = is_open(Fold::Calls(number), false);
                        let text = crate::i18n::plural("results.frames", lines.len());
                        if fold(ui, open, &text, "").clicked() {
                            toggled = Some(Fold::Calls(number));
                        }
                        number += 1;
                        for line in lines.iter().filter(|_| open) {
                            act = code_line(ui, (key, line), links.as_deref_mut()).or(act);
                        }
                    }
                }
            }
        }
        // What a test printed says the most when nothing went wrong.
        let texts = [
            (Kind::Code, Fold::Code, t!("results.part.code"), true),
            (
                Kind::Output,
                Fold::Output,
                t!("results.part.output"),
                !status.is_failure(),
            ),
        ];
        for (kind, which, name, at_first) in texts {
            let lines = part(kind);
            if lines.is_empty() {
                if kind == Kind::Output {
                    fold(ui, false, &name, &t!("results.part.empty"));
                }
                continue;
            }
            let open = is_open(which, at_first);
            if fold(ui, open, &name, "").clicked() {
                toggled = Some(which);
            }
            if open {
                let text = lines.join("\n");
                let id = (key, kind as u8);
                let link = ui.push_id(id, |ui| {
                    text_rows(ui, ("result-text", id), &text, links.as_deref_mut(), |_| {
                        None
                    })
                });
                act = link.inner.map(Act::Link).or(act);
            }
        }
        if let Some(fold) = toggled
            && !self.changed.remove(&fold)
        {
            self.changed.insert(fold);
        }
        act
    }
}

/// The name of the test with its state, and what can be done with it.
fn heading(
    ui: &mut Ui,
    case: &Case,
    key: &Key,
    (status, time): (Status, Option<std::time::Duration>),
    facts: &Facts,
) -> Option<Act> {
    let mut act = None;
    let roomy = ui.available_width() >= ROOMY;
    let size = vec2(ui.available_width(), 36.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if status.is_failure() {
            let text = t!("tests_panel.fix");
            let button = marks::button(ui, (MenuIcon::Sparkles, &text, &text), true, roomy);
            if button
                .on_hover_text(t!("tests_panel.fix.tooltip"))
                .clicked()
            {
                act = Some(Act::Fix(key.clone()));
            }
        }
        let text = t!("results.open");
        let button = marks::button(ui, (MenuIcon::OpenFile, &text, &text), true, roomy);
        let tip = t!("tests_panel.open.tooltip", id = case.id);
        if button.on_hover_text(tip).clicked() {
            act = Some(Act::Open(case.id.clone()));
        }
        // The row in the tree has a button with the name of the test.
        let (text, name) = (t!("results.run"), t!("results.run_chosen"));
        let free = !facts.busy;
        let button = marks::button(ui, (MenuIcon::Play, &text, &name), free, roomy);
        let tip = t!("tests_panel.run_one.tooltip");
        if button.on_hover_text(tip).clicked() {
            act = Some(Act::Run(vec![pick(case, key.1.clone())]));
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            marks::show(ui, status);
            let mut state = super::sentence(&status.name());
            if let Some(time) = time {
                state = format!("{state} · {}", test_time(time));
            }
            let state = RichText::new(state).size(text::SMALL).color(pal().muted);
            let name = match &key.1 {
                Some(set) => format!("{} · {}", case.name(), super::set_label(set)),
                None => case.name().to_owned(),
            };
            let name = name.replace('\n', "⏎");
            let name = RichText::new(name)
                .size(text::HEADING)
                .strong()
                .color(pal().ink);
            // The state gives way before the name does.
            let room = ui.available_width();
            let label = egui::Label::new(name).truncate();
            let label = ui
                .allocate_ui_with_layout(
                    vec2((room - 110.0).max(room * 0.6), 20.0),
                    Layout::left_to_right(Align::Center),
                    |ui| ui.add(label),
                )
                .inner;
            label.on_hover_text(&case.id);
            ui.add(egui::Label::new(state).truncate());
        });
    });
    act
}

pub(super) fn pick(case: &Case, set: Option<String>) -> Pick {
    Pick {
        set,
        file: case.file.clone(),
        ..Pick::whole(&case.id)
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    let text = RichText::new(text).size(text::SMALL).strong();
    ui.label(text.color(pal().muted));
}

/// A box in the color of a field, as wide as the panel.
fn boxed(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(pal().rail)
        .stroke(egui::Stroke::new(1.0_f32, pal().line))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(11, 8))
        .show(ui, |ui| {
            ui.set_width(width - 24.0);
            add(ui);
        });
}

fn wrapped(ui: &mut Ui, text: &str, color: egui::Color32) {
    let text = RichText::new(text).monospace().color(color);
    ui.add(egui::Label::new(text).wrap().selectable(true));
}

/// Why the test failed. What was thrown stands in a box with its class.
fn message(
    ui: &mut Ui,
    width: f32,
    lines: &[String],
    mut links: Option<&mut Links>,
) -> Option<Act> {
    let first = lines.first()?;
    let shown = &lines[..lines.len().min(MOST_LINES)];
    if let Some((class, message)) = thrown(first) {
        boxed(ui, width, |ui| {
            wrapped(ui, class, pal().error);
            let rest = std::iter::once(message).chain(shown[1..].iter().map(String::as_str));
            wrapped(ui, &rest.collect::<Vec<_>>().join("\n"), pal().ink);
        });
        return None;
    }
    let mut act = None;
    ui.scope(|ui| {
        ui.set_max_width(width);
        for (at, line) in shown.iter().enumerate() {
            let found = links.as_mut().and_then(|links| links.of(line));
            match found.filter(|found| !found.is_empty()) {
                Some(found) => {
                    let row = ui.push_id(("message", at), |ui| linked_row(ui, (at, line), &found));
                    act = row.inner.map(Act::Link).or(act.take());
                }
                None => wrapped(ui, if line.is_empty() { " " } else { line }, pal().ink),
            }
        }
        if lines.len() > shown.len() {
            wrapped(ui, "…", pal().muted);
        }
    });
    act
}

/// The two values as one text, where the lines that differ are marked.
fn difference(
    ui: &mut Ui,
    width: f32,
    (name, old): (&str, &[String]),
    (other, new): (&str, &[String]),
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (sign, name, color) in [('−', name, pal().green), ('+', other, pal().error)] {
            let text = RichText::new(format!("{sign} {name}"))
                .size(text::SMALL)
                .strong();
            ui.label(text.color(color));
        }
    });
    boxed(ui, width, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut row = |sign: &str, line: &str, color| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let sign = RichText::new(sign).monospace().color(color);
                ui.label(sign);
                wrapped(ui, if line.is_empty() { " " } else { line }, color);
            });
        };
        let (old, new) = (
            &old[..old.len().min(MOST_LINES)],
            &new[..new.len().min(MOST_LINES)],
        );
        for hunk in diff_lines(old, new) {
            match hunk {
                Hunk::Same(lines) => {
                    for line in lines {
                        row(" ", &line, pal().muted);
                    }
                }
                Hunk::Changed { a, b } => {
                    for line in a {
                        row("−", &line, pal().green);
                    }
                    for line in b {
                        row("+", &line, pal().error);
                    }
                }
            }
        }
    });
}

/// A line of the calls, with a link when its file is in the project.
fn code_line(ui: &mut Ui, (key, line): (&Key, &str), links: Option<&mut Links>) -> Option<Act> {
    // As the person knows the file, and not where a target has it.
    let here = links.as_ref().map(|links| links.here_line(line));
    let line = here.as_deref().unwrap_or(line);
    let found = links.and_then(|links| links.of(line));
    if let Some(found) = found.filter(|found| !found.is_empty()) {
        let row = ui.push_id((key, line), |ui| linked_row(ui, (0, line), &found));
        return row.inner.map(Act::Link);
    }
    let text = RichText::new(line).monospace().color(pal().muted);
    ui.add(egui::Label::new(text).extend());
    None
}

/// What is said in the middle when no test is chosen.
pub(super) fn nothing_chosen(
    ui: &mut Ui,
    (status, color): (Status, egui::Color32),
    (title, text): (&str, &str),
    again: Option<&str>,
) -> bool {
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.5 - 60.0).max(8.0));
        let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), egui::Sense::hover());
        let name = status.name();
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &*name));
        if status == Status::Passed {
            let stroke = egui::Stroke::new(2.0_f32, color);
            ui.painter().circle_stroke(rect.center(), 12.0, stroke);
            marks::paint(ui, rect.center(), 0.9, status, color);
        } else {
            marks::paint(ui, rect.center(), 2.0, status, color);
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(title)
                .size(text::HEADING)
                .strong()
                .color(pal().ink),
        );
        ui.label(RichText::new(text).color(pal().muted));
        if let Some(again) = again {
            ui.add_space(6.0);
            let button = (MenuIcon::Play, again, again);
            clicked = marks::button(ui, button, true, true).clicked();
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_in_packages_are_put_together() {
        let lines = [
            "/app/tests/A.php:3",
            "/app/vendor/x/a.php:1",
            "/app/vendor/x/b.php:2",
            "/app/src/B.php:9",
        ];
        let lines = lines.map(str::to_owned);
        assert_eq!(
            calls(&lines),
            [
                Calls::Own("/app/tests/A.php:3"),
                Calls::Installed(&lines[1..3]),
                Calls::Own("/app/src/B.php:9"),
            ]
        );
    }

    #[test]
    fn only_a_class_of_errors_stands_apart() {
        assert_eq!(
            thrown("App\\LogicException: You cannot: x"),
            Some(("App\\LogicException", "You cannot: x"))
        );
        for line in ["sum is wrong: 4", "Failed asserting that Error: x", "Error"] {
            assert_eq!(thrown(line), None, "{line}");
        }
    }
}
