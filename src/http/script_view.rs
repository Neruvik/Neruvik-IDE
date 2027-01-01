//! The tabs under the response in the dock: the tests, the output of the script before the
//! request, the output of the handler after it, and the errors of both.

use super::{
    pipeline::describe,
    script::{Assertion, Failure, Level, Phase, Run, Stop, protocol::TestResult},
    tabs::Tab,
};
use crate::button::ActionButton;
use crate::empty_state::EmptyState;
use crate::message::Message;
use crate::tabs::{self, TabStrip};
use crate::theme::tab;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, Frame, RichText, Ui, language, pal};
use egui::{FontId, Sense, Stroke, vec2};
use std::path::PathBuf;

/// How far the content is set in from the dock's edge, as in the design.
pub(super) const SIDE: i8 = 19;

/// A place in a file the person asked to go to.
pub(super) struct Goto {
    file: PathBuf,
    line: usize,
}

/// The tests of every script that ran, in the order they ran.
pub(super) fn tests(runs: &[Run]) -> Vec<&TestResult> {
    runs.iter().flat_map(|run| &run.report.tests).collect()
}

/// `1/2`: how many tests passed of how many ran; none when no test ran.
pub(super) fn test_badge(runs: &[Run]) -> Option<(String, bool)> {
    let all = tests(runs);
    let passed = all.iter().filter(|test| test.passed).count();
    (!all.is_empty()).then(|| (format!("{passed}/{}", all.len()), passed == all.len()))
}

/// The tab a failed script is shown in, when there is one.
pub(super) fn failed_tab(runs: &[Run]) -> Option<Tab> {
    runs.iter()
        .find(|run| run.report.error.is_some())
        .map(|run| match run.phase {
            Phase::Pre => Tab::Pre,
            Phase::Post => Tab::Post,
        })
}

pub(super) fn heading(ui: &mut Ui, text: impl Into<String>) {
    ui.label(
        RichText::new(text.into())
            .size(text::CAPTION)
            .strong()
            .color(pal().muted),
    );
}

pub(super) fn mono(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(FontId::monospace(text::SMALL))
        .color(color)
}

/// `source  text`: a line of the output, the source muted and padded to a column.
fn output_line(ui: &mut Ui, source: &str, text: &str, color: Color32) {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().interact_size.y = 14.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(mono(format!("{source:<12}"), pal().muted));
        ui.add(egui::Label::new(mono(format!("  {text}"), color)).wrap());
    });
}

pub(super) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, pal().soft_line),
    );
}

/// The localized text of what a failed `client.assert` saw.
fn assertion_text(assertion: &Assertion) -> String {
    match assertion {
        Assertion::False => t!("http.tests.assert.false").into_owned(),
        Assertion::Missing(got) => t!("http.tests.assert.missing", got = got).into_owned(),
    }
}

/// Why a test failed, with where.
fn failure_text(test: &TestResult) -> String {
    let why = test
        .message
        .clone()
        .or_else(|| test.assertion.as_ref().map(assertion_text))
        .unwrap_or_default();
    match (&test.file, test.line) {
        (Some(file), Some(line)) => format!("{why}  ·  {file}:{line}"),
        _ => why,
    }
}

impl App {
    /// The tabs of the pages, and the room between them and the buttons at the right, which take
    /// `taken`. `headers` is how many headers came, and `scripts` adds the pages of the scripts.
    pub(super) fn http_page_tabs(
        &mut self,
        ui: &mut Ui,
        headers: usize,
        scripts: bool,
        taken: f32,
    ) -> (tabs::Shown<Tab>, egui::Rect) {
        // Other panels have a "History" and "Tests" too.
        let new = |tab, title: std::borrow::Cow<'_, str>| {
            let name = t!("http.tab.access", name = title);
            tabs::Tab::new(tab, title).name(name)
        };
        let mut items = vec![new(Tab::Response, t!("http.tab.response"))];
        if headers > 0 {
            let name = t!("http.tab.headers.access", count = headers);
            let tab = new(Tab::Headers, t!("http.tab.headers")).count(headers);
            items.push(tab.name(name));
        }
        if self.http.sent.is_some() {
            items.push(new(Tab::Request, t!("http.tab.request")));
            items.push(new(Tab::History, t!("http.tab.history")));
        }
        if scripts && self.http.has_script_tabs() {
            let title = t!("http.tab.tests");
            let badge = test_badge(&self.http.scripts);
            items.push(match badge {
                Some((text, passed)) => {
                    let name = t!("http.tab.tests.access", passed = text);
                    new(Tab::Tests, title).badge(text, !passed).name(name)
                }
                None => new(Tab::Tests, title),
            });
            items.push(new(Tab::Pre, t!("http.tab.pre")));
            items.push(new(Tab::Post, t!("http.tab.post")));
            items.push(new(Tab::Auth, t!("http.tab.auth")));
        }
        let there: Vec<Tab> = items.iter().map(tabs::Tab::value).collect();
        self.settle_page(&there);
        let strip = TabStrip::new(t!("http.tabs"), items).room(taken);
        let shown = strip.show(ui, &mut self.http.tab);
        if shown.changed {
            // Other windows and tools can add to the history too.
            self.http.past.expire();
        }
        let rest = shown.rest;
        let room = rest.with_max_x(rest.right() - taken);
        (shown, room.with_min_x(rest.left() + 2.0 * tab::PADDING))
    }

    /// The tab that `self.http.tab` names, below the strip.
    pub(super) fn http_tab_content(&mut self, ui: &mut Ui, headers: &[(String, String)]) {
        let goto = match self.http.tab {
            Tab::Tests => self.tests_tab(ui),
            Tab::Pre => self.script_tab(ui, Phase::Pre),
            Tab::Post => self.script_tab(ui, Phase::Post),
            Tab::Auth => {
                self.auth_tab(ui);
                None
            }
            Tab::Request => {
                self.request_tab(ui);
                None
            }
            Tab::History => {
                self.past_tab(ui);
                None
            }
            Tab::Headers => {
                Self::headers_tab(ui, headers);
                None
            }
            Tab::Response => None,
        };
        if let Some(goto) = goto {
            self.open_at(
                &goto.file,
                language::Position {
                    line: goto.line.saturating_sub(1),
                    character: 0,
                },
            );
        }
    }

    fn tests_tab(&mut self, ui: &mut Ui) -> Option<Goto> {
        let runs = std::mem::take(&mut self.http.scripts);
        let mut goto = None;
        egui::ScrollArea::vertical()
            .id_salt("http-tests")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let all = tests(&runs);
                if all.is_empty() && runs.iter().all(|run| run.report.error.is_none()) {
                    EmptyState::new(MenuIcon::List, t!("http.tests.none"))
                        .about(t!("http.tests.none.about"))
                        .show(ui);
                    return;
                }
                if !all.is_empty() {
                    let passed = all.iter().filter(|test| test.passed).count();
                    let summary = format!(
                        "{}   ·   {}   ·   {}",
                        crate::i18n::plural("http.tests.count", all.len()),
                        crate::i18n::plural("http.tests.passed", passed),
                        crate::i18n::plural("http.tests.failed", all.len() - passed),
                    );
                    Frame::new()
                        .inner_margin(egui::Margin {
                            left: SIDE,
                            top: 9,
                            bottom: 9,
                            right: SIDE,
                        })
                        .show(ui, |ui| {
                            ui.label(RichText::new(summary).size(text::SMALL).color(pal().muted));
                        });
                    for (index, test) in all.iter().enumerate() {
                        test_row(ui, test, index == 0);
                    }
                    rule(ui);
                }
                goto = Self::script_errors(ui, &runs, None);
                output_section(ui, &runs, None);
            });
        self.http.scripts = runs;
        goto
    }

    /// The tab of one script: what it set, what it wrote, and how it ended.
    fn script_tab(&mut self, ui: &mut Ui, phase: Phase) -> Option<Goto> {
        let runs: Vec<Run> = self
            .http
            .scripts
            .iter()
            .filter(|run| run.phase == phase)
            .cloned()
            .collect();
        let mut goto = None;
        egui::ScrollArea::vertical()
            .id_salt(("http-script", phase == Phase::Pre))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if runs.is_empty() {
                    let key = match phase {
                        Phase::Pre => "http.script.none.pre",
                        Phase::Post => "http.script.none.post",
                    };
                    note(ui, &t!(key));
                    return;
                }
                let set = variables_set(&runs);
                if !set.is_empty() {
                    Frame::new()
                        .inner_margin(egui::Margin {
                            left: SIDE,
                            top: 12,
                            bottom: 0,
                            right: SIDE,
                        })
                        .show(ui, |ui| {
                            heading(ui, t!("http.script.variables"));
                            ui.add_space(9.0);
                            ui.spacing_mut().interact_size.y = 14.0;
                            for (name, value) in &set {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(mono(name.clone(), pal().blue));
                                    ui.label(mono(" =", pal().ink));
                                    ui.label(mono(format!(" {value}"), value_color(value)));
                                });
                                ui.add_space(6.0);
                            }
                        });
                }
                goto = Self::script_errors(ui, &runs, Some(phase));
                output_section(ui, &runs, Some(phase));
                if runs.iter().any(|run| run.report.error.is_none()) {
                    let run = runs.iter().find(|run| run.report.error.is_none());
                    let ms = run.map_or(0, |run| run.report.elapsed_ms);
                    let key = match phase {
                        Phase::Pre => "http.script.done.pre",
                        Phase::Post => "http.script.done.post",
                    };
                    Frame::new()
                        .inner_margin(egui::Margin {
                            left: SIDE,
                            top: 10,
                            bottom: 8,
                            right: SIDE,
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("✓").color(pal().green));
                                ui.label(
                                    RichText::new(t!(key, ms = ms))
                                        .size(text::SMALL)
                                        .color(pal().muted),
                                );
                            });
                        });
                }
            });
        goto
    }

    /// The cards of the scripts that failed, and the note that the run goes on.
    fn script_errors(ui: &mut Ui, runs: &[Run], phase: Option<Phase>) -> Option<Goto> {
        let failed: Vec<&Run> = runs
            .iter()
            .filter(|run| run.report.error.is_some() && phase.is_none_or(|p| p == run.phase))
            .collect();
        let mut goto = None;
        for run in &failed {
            if let Some(failure) = &run.report.error {
                goto = error_message(ui, run, failure).or(goto.take());
            }
        }
        if !failed.is_empty() {
            Frame::new()
                .inner_margin(egui::Margin {
                    left: SIDE,
                    top: 8,
                    bottom: 8,
                    right: SIDE,
                })
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(t!("http.script.errors_note"))
                            .size(text::SMALL)
                            .color(pal().muted),
                    );
                });
        }
        goto
    }
}

pub(super) fn note(ui: &mut Ui, text: &str) {
    Frame::new()
        .inner_margin(egui::Margin {
            left: SIDE,
            top: 12,
            bottom: 8,
            right: SIDE,
        })
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(text::SMALL).color(pal().muted));
        });
}

/// The variables the scripts of `runs` set, with their values.
fn variables_set(runs: &[Run]) -> Vec<(String, String)> {
    let mut set: Vec<(String, String)> = Vec::new();
    for run in runs {
        for (name, value) in run
            .report
            .variables
            .set
            .iter()
            .chain(&run.report.globals.set)
        {
            set.retain(|(known, _)| known != name);
            set.push((name.clone(), value.clone()));
        }
    }
    set
}

fn value_color(value: &str) -> Color32 {
    if value.parse::<f64>().is_ok() {
        pal().amber
    } else {
        pal().green
    }
}

/// `WYJŚCIE SKRYPTU` and its lines: what the scripts set, and what they logged.
fn output_section(ui: &mut Ui, runs: &[Run], phase: Option<Phase>) {
    let mut lines: Vec<(String, String, Color32)> = Vec::new();
    for run in runs
        .iter()
        .filter(|run| phase.is_none_or(|p| p == run.phase))
    {
        let report = &run.report;
        let sources = [
            ("request.variables.set", &report.variables.set),
            ("client.global.set", &report.globals.set),
        ];
        for (source, set) in sources {
            lines.extend(
                set.keys()
                    .map(|name| (source.to_owned(), name.clone(), pal().ink)),
            );
        }
        lines.extend(
            report
                .globals
                .cleared
                .iter()
                .map(|name| ("client.global.clear".to_owned(), name.clone(), pal().ink)),
        );
        for log in &report.logs {
            let color = match log.level {
                Level::Log => pal().ink,
                Level::Warn => pal().amber,
                Level::Error => pal().error,
            };
            let source = match log.level {
                Level::Log => "client.log",
                Level::Warn => "console.warn",
                Level::Error => "console.error",
            };
            lines.push((source.to_owned(), log.text.clone(), color));
        }
    }
    if lines.is_empty() {
        return;
    }
    Frame::new()
        .inner_margin(egui::Margin {
            left: SIDE,
            top: 16,
            bottom: 0,
            right: SIDE,
        })
        .show(ui, |ui| {
            heading(ui, t!("http.script.output"));
            ui.add_space(9.0);
            for (source, text, color) in &lines {
                output_line(ui, source, text, *color);
                ui.add_space(6.0);
            }
        });
}

fn test_row(ui: &mut Ui, test: &TestResult, first: bool) {
    if !first {
        rule(ui);
    }
    let failed = !test.passed;
    Frame::new()
        .inner_margin(egui::Margin {
            left: SIDE + 3,
            top: 10,
            bottom: 8,
            right: SIDE,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.spacing_mut().interact_size.y = 16.0;
            ui.horizontal(|ui| {
                let (icon, color) = if failed {
                    ("✕", pal().error)
                } else {
                    ("✓", pal().green)
                };
                ui.label(RichText::new(icon).color(color));
                ui.add_space(8.0);
                let name = RichText::new(&test.name).size(text::BODY).color(pal().ink);
                ui.label(if failed { name.strong() } else { name });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let time = format!("{} ms", test.elapsed_ms);
                    ui.label(RichText::new(time).size(text::SMALL).color(pal().muted));
                });
            });
            if failed {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(
                        RichText::new(failure_text(test))
                            .size(text::SMALL)
                            .color(pal().error),
                    );
                });
            }
        });
}

/// The card for one script that did not finish; whether "Go to line" was clicked.
fn error_message(ui: &mut Ui, run: &Run, failure: &Failure) -> Option<Goto> {
    let mut goto = None;
    // Where the engine was when it stopped a script is not known, so the script's start stands
    // in for it.
    let stopped = failure.stop.is_some();
    let file = failure
        .file
        .clone()
        .filter(|_| !stopped)
        .unwrap_or_else(|| run.name.clone());
    let line = if stopped {
        run_line(run)
    } else {
        failure.line.unwrap_or(0)
    };
    Frame::new()
        .inner_margin(egui::Margin {
            left: SIDE,
            top: 10,
            bottom: 0,
            right: SIDE,
        })
        .show(ui, |ui| {
            let (title, place, code) = stopped_by(run, failure, &file, line);
            let message = Message::error(place)
                .title(title)
                .action(ActionButton::secondary(t!("http.script.goto")));
            let code = |ui: &mut Ui| {
                if let Some(code) = code {
                    ui.add_space(6.0);
                    code_line(ui, line, code, failure.column);
                }
            };
            let go = message.show_with(ui, code).1;
            if go.is_some_and(|go| go.clicked()) {
                goto = Some(Goto {
                    file: PathBuf::from(&file),
                    line: line.max(1),
                });
            }
        });
    goto
}

/// The line the script starts at, for a failure that has no line of its own.
fn run_line(run: &Run) -> usize {
    run.source
        .lines()
        .position(|line| !line.trim().is_empty())
        .map_or(1, |at| at + 1)
}

/// What stopped a script, where, and the line of code there.
fn stopped_by<'a>(
    run: &'a Run,
    failure: &Failure,
    file: &str,
    line: usize,
) -> (String, String, Option<&'a str>) {
    if failure.stop.is_some() {
        let title = describe(failure, std::path::Path::new(&run.name));
        let title = title.split(" (").next().unwrap_or(&title).to_owned();
        let title = match failure.stop {
            Some(Stop::Time) => t!(
                "http.script.stopped.time_limit",
                secs = run.limits.time_ms / 1000
            )
            .into_owned(),
            _ => title,
        };
        let phase = match run.phase {
            Phase::Pre => t!("http.tab.pre"),
            Phase::Post => t!("http.tab.post"),
        };
        let place = if line > 0 {
            format!("{phase}  ·  {}", t!("http.script.at_line", line = line))
        } else {
            phase.into_owned()
        };
        return (title, place, None);
    }
    let title = if failure.message.is_empty() {
        failure.kind.clone()
    } else {
        format!("{}: {}", failure.kind, failure.message)
    };
    if line == 0 {
        return (title, String::new(), None);
    }
    let place = match failure.column {
        Some(column) => format!("{file}:{line}:{column}"),
        None => format!("{file}:{line}"),
    };
    (title, place, run.code_at(file, line))
}

/// The line of code with the failing word in red and carets under it.
fn code_line(ui: &mut Ui, number: usize, code: &str, column: Option<usize>) {
    let chars: Vec<char> = code.chars().collect();
    let start = column
        .map(|column| column.saturating_sub(1))
        .filter(|at| *at < chars.len());
    let word_length = start.map_or(0, |at| {
        chars[at..]
            .iter()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            .count()
    });
    let (before, word, after) = match start {
        Some(at) if word_length > 0 => (
            chars[..at].iter().collect::<String>(),
            chars[at..at + word_length].iter().collect::<String>(),
            chars[at + word_length..].iter().collect::<String>(),
        ),
        _ => (code.to_owned(), String::new(), String::new()),
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(mono(format!("{number:<3}"), pal().comment));
        ui.label(mono(before.clone(), pal().ink));
        ui.label(mono(word.clone(), pal().error));
        ui.label(mono(after, pal().ink));
    });
    if !word.is_empty() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let pad = 3 + before.chars().count();
            ui.label(mono(" ".repeat(pad), pal().ink));
            ui.label(mono("^".repeat(word.chars().count()), pal().error));
        });
    }
}
