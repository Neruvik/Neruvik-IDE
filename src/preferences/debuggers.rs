//! The settings page of a debugger, as its plugin describes it: what was found, what sets it right,
//! and the fields of the project.

use super::view::Actions;
use super::widgets::{COLUMN, Hint, hint_row, page_header, paint_semibold, setting_row};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, IconButton};
use crate::card::Card;
use crate::debugger::plugins::Found;
use crate::debugger::setup::{Unwritten, Visit};
use crate::dialog::{self, Surface};
use crate::drop_down::{Choice, DropDown};
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::{control, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{App, Color32, Context, FontId, Frame, RichText, Stroke, Ui, pal};
use egui::text::LayoutJob;
use egui::{
    Align, Align2, Label, Layout, Margin, Rect, Role, Sense, TextFormat, WidgetInfo, pos2, vec2,
};
use neruvik_plugin_api::debuggers::setup::{Change, Check, Field, FieldKind, Level, Report, Steps};

/// The height of a check, and of the title of a card.
const ROW: f32 = 34.0;
const TITLE: f32 = 46.0;
/// The room at the sides of a card.
const SIDE: f32 = 16.0;
/// Where the value of a check starts.
const VALUE: f32 = 230.0;
const FIELD: f32 = 300.0;

/// What the person wants from the page.
enum Wish {
    Save,
    Check,
    LookIn(Option<String>),
    Change,
    Terminal(String),
    Visit,
    Targets,
}

impl App {
    /// The page of the chosen debugger. In a search it has no header.
    pub(super) fn debugger_settings(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        header: bool,
    ) -> Actions {
        let mut actions = Actions::default();
        if self.workspace.is_none() {
            ui.label(RichText::new(t!("prefs.project.none")).color(pal().muted));
            return actions;
        }
        let Some(found) = self.debugger_page().cloned() else {
            let text = if self.debugger.known.is_asking() {
                t!("debugger.asks_plugins").into_owned()
            } else if let Some(problem) = self.debugger.known.problem() {
                problem.to_owned()
            } else {
                t!("debugger.setup.none").into_owned()
            };
            ui.label(RichText::new(text).color(pal().muted));
            return actions;
        };
        let name = crate::debugger::setup::name_of(&found);
        self.debugger.pages.choose(name);
        self.look_at_debugger(&found, ctx);
        ui.set_max_width(ui.available_width().min(COLUMN));
        let mut wish = self.debugger_header(ui, &found, header);
        wish = self.found_card(ui, &found).or(wish);
        let report = self.debugger.pages.report();
        let report = report.and_then(|report| report.as_ref().ok()).cloned();
        if let Some(steps) = report.as_ref().and_then(|report| report.steps.as_ref()) {
            ui.add_space(12.0);
            wish = steps_card(ui, steps).or(wish);
        }
        ui.add_space(12.0);
        wish = self.fields_card(ui, &found).or(wish);
        self.change_dialog(ctx);
        match wish {
            None => {}
            Some(Wish::Save) => self.save_debugger_page(&found),
            Some(Wish::Check) => self.debugger.pages.check(),
            Some(Wish::LookIn(target)) => self.debugger.pages.look_in(target),
            Some(Wish::Change) => self.debugger.pages.ask_to_change(),
            Some(Wish::Visit) => self.visit_page(ctx),
            Some(Wish::Targets) => actions.edit_runs = true,
            Some(Wish::Terminal(command)) => {
                self.shell.interactive = true;
                self.shell.typed = Some(command);
                self.show_panel(crate::Dock::Terminal.into());
            }
        }
        actions
    }

    /// The title, with the button that saves the fields at its right.
    fn debugger_header(&mut self, ui: &mut Ui, found: &Found, header: bool) -> Option<Wish> {
        let about = found.debugger.setup.as_ref()?;
        let (draft, changed) = self.debugger_draft(found);
        let right = about
            .fields
            .iter()
            .all(|it| draft.problem(it.kind).is_none());
        let save = ActionButton::primary(t!("debugger.setup.write")).enabled(changed && right);
        if !header {
            let saves = changed && ui.add(save).clicked();
            ui.add_space(10.0);
            return saves.then_some(Wish::Save);
        }
        let crumbs = [
            t!("rail.settings").into_owned(),
            t!("prefs.page.project").into_owned(),
            t!("debugger.setup.title").into_owned(),
            found.debugger.name.clone(),
        ];
        let subtitle = t!(
            "debugger.setup.subtitle",
            name = about.name,
            plugin = found.name
        );
        let (top, edge) = (ui.cursor().top(), ui.max_rect().right());
        page_header(ui, &crumbs, &found.debugger.name, &subtitle);
        let bottom = ui.min_rect().bottom();
        let size = vec2(save.width(ui), control::HEIGHT);
        // Beside the title and the line below it.
        let middle = f32::midpoint(top + 20.0, bottom);
        let place = Rect::from_min_size(pos2(edge - size.x, middle - size.y / 2.0), size);
        let id = ui.scope_id().with("save-debugger");
        let saves = save.show_at(ui, id, place).clicked();
        ui.add_space(24.0);
        saves.then_some(Wish::Save)
    }

    /// What the plugin found, and what it can set right.
    fn found_card(&self, ui: &mut Ui, found: &Found) -> Option<Wish> {
        let about = found.debugger.setup.as_ref()?;
        let pages = &self.debugger.pages;
        let mut wish = None;
        let checking = pages.is_checking();
        let report = pages.report();
        let (text, tone) = state(report, checking);
        card(ui, |ui| {
            title_row(
                ui,
                &about.name,
                |ui| {
                    ui.add(Badge::new(text, tone));
                },
                |ui| {
                    if about.targets {
                        wish = self.checked_place(ui);
                    }
                    let label = if report.is_some() {
                        t!("debugger.setup.again")
                    } else {
                        t!("debugger.setup.check")
                    };
                    let again = ActionButton::quiet(label).icon(MenuIcon::Refresh).toolbar();
                    if ui.add(again.busy(checking)).clicked() {
                        wish = Some(Wish::Check);
                    }
                },
            );
            match report {
                _ if checking && report.is_none() => {}
                Some(Ok(report)) => {
                    for check in &report.checks {
                        check_row(ui, check);
                    }
                    if report.checks.is_empty() {
                        quiet_row(ui, &t!("debugger.setup.ask"));
                    }
                    if let Some(change) = &report.change {
                        wish = change_row(ui, change).or(wish.take());
                    }
                }
                Some(Err(error)) => {
                    divider(ui);
                    padded(ui, |ui| Message::error(error).show(ui));
                }
                None if pages.target.is_some() => quiet_row(ui, &t!("debugger.setup.ask_target")),
                None => {}
            }
        });
        wish
    }

    /// Where the plugin looks: this computer or a run target.
    fn checked_place(&self, ui: &mut Ui) -> Option<Wish> {
        let here = Choice::new(Some(None), t!("targets.local"));
        let targets = self.run_targets.iter().map(|target| {
            let name = format!("{} · {}", target.saved.name, target.saved.kind_name);
            Choice::new(Some(Some(target.saved.id.clone())), name)
        });
        // The last one opens the page with the targets.
        let more = Choice::new(None, t!("tests_panel.targets")).apart();
        let options = std::iter::once(here).chain(targets).chain([more]);
        let shown = Some(self.debugger.pages.target.clone());
        let list = DropDown::new(t!("debugger.setup.where"), options);
        let picked = list.toolbar().width(200.0).draw(ui, &shown).picked;
        match picked.filter(|picked| *picked != shown)? {
            Some(target) => Some(Wish::LookIn(target)),
            None => Some(Wish::Targets),
        }
    }

    /// The settings of the project that the debugger uses.
    fn fields_card(&mut self, ui: &mut Ui, found: &Found) -> Option<Wish> {
        let about = found.debugger.setup.as_ref()?;
        if about.fields.is_empty() {
            return None;
        }
        let has = |kind| about.fields.iter().any(|field| field.kind == kind);
        let visits = has(FieldKind::Address);
        let title = if has(FieldKind::Port) {
            t!("debugger.setup.connection")
        } else {
            t!("debugger.setup.adapter")
        };
        let visit = self.debugger.pages.visit.clone();
        let (draft, changed) = self.debugger_draft(found);
        let ready = !changed && !draft.address.is_empty();
        let mut wish = None;
        card(ui, |ui| {
            title_row(
                ui,
                &title,
                |_| {},
                |ui| {
                    if visits {
                        let text = RichText::new(visit_state(&visit)).size(text::SMALL);
                        ui.add(Label::new(text.color(pal().muted)).truncate());
                    }
                },
            );
            for field in &about.fields {
                let problem = draft.problem(field.kind);
                setting(ui, |ui| {
                    field_row(ui, field, draft.text(field.kind), problem.as_deref());
                });
            }
            if visits {
                setting(ui, |ui| wish = visit_row(ui, ready, &visit));
            }
        });
        wish
    }

    /// The question whether to write a file, with all that is written.
    fn change_dialog(&mut self, ctx: &Context) {
        let Some(asking) = &self.debugger.pages.asking else {
            return;
        };
        let (change, busy) = (&asking.change, asking.is_writing());
        let surface = Surface::new("debugger-change", 560.0).name(&change.title);
        let answer = surface.show(ctx, Answer::Close, |ui, form| {
            ui.spacing_mut().item_spacing.y = 8.0;
            dialog::heading(ui, &change.title);
            ui.add_space(4.0);
            let about = RichText::new(&change.about).size(text::BODY);
            ui.add(Label::new(about.color(pal().muted)).wrap());
            if !change.file.is_empty() {
                let file = RichText::new(&change.file).size(text::SMALL).monospace();
                ui.add(Label::new(file.color(pal().ink)).selectable(true).wrap());
            }
            code_block(ui, &change.text);
            for notice in &change.notices {
                Message::warning(&notice.text).title(&notice.title).show(ui);
            }
            match &asking.problem {
                Some(Unwritten::Write(error)) => {
                    let text = t!("debugger.setup.write_failed", error = error);
                    Message::error(text).show(ui);
                }
                Some(Unwritten::Restart(error)) => {
                    let text = t!("debugger.setup.restart_failed", error = error);
                    Message::error(text).show(ui);
                }
                None => {}
            }
            let mut answer = None;
            dialog::buttons(ui, |ui| {
                for choice in dialog::from_right(ui.ctx(), Answer::ALL) {
                    let Some(button) = choice.button(change, busy) else {
                        continue;
                    };
                    let response = ui.add(button);
                    if choice == Answer::Close {
                        // Nothing is written by pressing Enter too soon.
                        form.first(&response);
                    }
                    if response.clicked() {
                        answer = Some(choice);
                    }
                }
            });
            answer
        });
        match answer {
            None => {}
            Some(Answer::Close) => self.debugger.pages.asking = None,
            Some(Answer::Write) => self.write_debugger_change(false, ctx),
            Some(Answer::Restart) => self.write_debugger_change(true, ctx),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Close,
    Write,
    /// Writes, and has the server read it.
    Restart,
}

impl Answer {
    /// The action first.
    const ALL: [Self; 3] = [Self::Restart, Self::Write, Self::Close];

    fn button(self, change: &Change, busy: bool) -> Option<ActionButton> {
        let restarts = change.restart.is_some();
        let button = match self {
            Self::Close if change.write.is_none() => {
                return Some(ActionButton::primary(t!("common.close")));
            }
            Self::Close => return Some(ActionButton::quiet(t!("common.cancel"))),
            Self::Write if restarts => {
                ActionButton::secondary(t!("debugger.setup.only_write")).enabled(!busy)
            }
            Self::Write => ActionButton::primary(t!("debugger.setup.write")).busy(busy),
            Self::Restart if restarts => {
                ActionButton::primary(t!("debugger.setup.write_restart")).busy(busy)
            }
            Self::Restart => return None,
        };
        change.write.is_some().then_some(button)
    }
}

/// How the debugger is, in two words.
fn state(report: Option<&Result<Report, String>>, checking: bool) -> (String, Tone) {
    if checking {
        return (t!("debugger.setup.checking").into_owned(), Tone::Neutral);
    }
    let report = match report {
        Some(Ok(report)) if !report.checks.is_empty() => report,
        Some(Err(_)) => return (t!("debugger.setup.failed").into_owned(), Tone::Error),
        _ => return (t!("debugger.setup.unchecked").into_owned(), Tone::Neutral),
    };
    if !report.missing.is_empty() {
        return (report.missing.clone(), Tone::Error);
    }
    let count = |level| {
        let checks = report.checks.iter();
        checks.filter(|check| check.level == level).count()
    };
    let (wrong, limited) = (count(Level::Wrong), count(Level::Limited));
    match (wrong, limited) {
        (0, 0) => (t!("debugger.setup.ready").into_owned(), Tone::Success),
        (0, n) => (
            t!("debugger.setup.works", n = n).into_owned(),
            Tone::Warning,
        ),
        _ => (
            t!("debugger.setup.to_fix", n = wrong + limited).into_owned(),
            Tone::Warning,
        ),
    }
}

fn visit_state(visit: &Visit) -> String {
    match visit {
        Visit::Never | Visit::Failed(_) | Visit::Stranger(_) | Visit::Nobody => {
            t!("debugger.setup.page.never").into_owned()
        }
        Visit::Opening | Visit::Waiting { .. } => t!("debugger.setup.page.waiting").into_owned(),
        Visit::Connected(program) => {
            t!("debugger.setup.page.connected", program = program).into_owned()
        }
    }
}

/// A card whose rows reach its edges.
fn card(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    Card::new().flush().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        contents(ui);
    });
}

fn divider(ui: &Ui) {
    let (left, top) = (ui.max_rect().x_range(), ui.cursor().top());
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter().hline(left, top, line);
}

fn padded<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::new().inner_margin(Margin::symmetric(16, 12));
    frame.show(ui, contents).inner
}

/// A setting between two lines of a card. Its own line falls on the lower one.
fn setting(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    divider(ui);
    let margin = Margin {
        bottom: -1,
        ..Margin::symmetric(16, 0)
    };
    let shown = Frame::new().inner_margin(margin).show(ui, contents);
    // That line is fainter, and would be a gap in the edge of the card.
    let inside = shown.response.rect.x_range().shrink(SIDE);
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter().hline(inside, ui.cursor().top() + 0.5, line);
}

/// The title of a card with something beside it, and controls from the right.
fn title_row(
    ui: &mut Ui,
    title: &str,
    beside: impl FnOnce(&mut Ui),
    controls: impl FnOnce(&mut Ui),
) {
    let size = vec2(ui.available_width(), TITLE);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let inside = rect.shrink2(vec2(SIDE, 0.0));
    let builder = egui::UiBuilder::new().max_rect(inside);
    let layout = Layout::left_to_right(Align::Center);
    let mut left = ui.new_child(builder.id_salt((title, "title")).layout(layout));
    left.spacing_mut().item_spacing.x = 12.0;
    let font = FontId::proportional(text::BODY);
    let galley = left
        .painter()
        .layout_no_wrap(title.to_owned(), font.clone(), pal().ink);
    let (place, response) = left.allocate_exact_size(galley.size(), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
    let corner = place.left_top();
    paint_semibold(&left, corner, Align2::LEFT_TOP, title, font, pal().ink);
    beside(&mut left);
    let taken = left.min_rect().right() + 12.0;
    let room = Rect::from_min_max(pos2(taken.min(inside.right()), inside.top()), inside.max);
    let layout = Layout::right_to_left(Align::Center);
    let builder = egui::UiBuilder::new().max_rect(room);
    let mut right = ui.new_child(builder.id_salt((title, "controls")).layout(layout));
    right.spacing_mut().item_spacing.x = 10.0;
    controls(&mut right);
}

fn quiet_row(ui: &mut Ui, text: &str) {
    divider(ui);
    padded(ui, |ui| {
        let text = RichText::new(text).size(text::SMALL).color(pal().muted);
        ui.add(Label::new(text).wrap());
    });
}

/// One thing that the plugin looked at.
fn check_row(ui: &mut Ui, check: &Check) {
    divider(ui);
    let size = vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let spoken = [&*check.name, &*check.value, &*check.note];
    let spoken: Vec<&str> = spoken.into_iter().filter(|it| !it.is_empty()).collect();
    let spoken = spoken.join(", ");
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
    let (icon, tint, ink) = match check.level {
        Level::Right => (MenuIcon::CircleCheck, pal().green, pal().ink),
        Level::Limited => (MenuIcon::Warning, pal().amber, pal().amber),
        Level::Wrong => (MenuIcon::CircleX, pal().error, pal().error),
    };
    let middle = rect.center().y;
    let place = pos2(rect.left() + SIDE + 8.0, middle);
    let place = Rect::from_center_size(place, vec2(16.0, 16.0));
    menu_icons::paint(ui, place, icon, tint);
    let mut cut = false;
    let mut write = |from: f32, to: f32, text: &str, font: FontId, ink: Color32, right: bool| {
        let mut job = LayoutJob::simple_singleline(text.to_owned(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width((to - from).max(0.0));
        let galley = ui.painter().layout_job(job);
        cut |= galley.elided;
        let left = if right { to - galley.size().x } else { from };
        let corner = pos2(left, middle - galley.size().y / 2.0);
        let width = galley.size().x;
        ui.painter().galley(corner, galley, ink);
        left + width
    };
    let (left, edge) = (rect.left() + SIDE, rect.right() - SIDE);
    let value = left + VALUE.min((edge - left) * 0.4);
    let name = FontId::proportional(text::BODY);
    write(
        left + 28.0,
        value - 8.0,
        &check.name,
        name,
        pal().ink,
        false,
    );
    // The note says what to do, so the value gives way.
    let most = if check.note.is_empty() {
        edge
    } else {
        value + (edge - value) * 0.4
    };
    let font = FontId::monospace(text::SMALL);
    let end = write(value, most, &check.value, font, ink, false);
    let font = FontId::proportional(text::SMALL);
    write(end + 12.0, edge, &check.note, font, pal().muted, true);
    if cut {
        response.on_hover_text(spoken);
    }
}

/// Offers what the plugin can write.
fn change_row(ui: &mut Ui, change: &Change) -> Option<Wish> {
    divider(ui);
    let writes = change.write.is_some();
    padded(ui, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let button = if writes {
                ActionButton::primary(t!("debugger.setup.set")).icon(MenuIcon::Sparkles)
            } else {
                ActionButton::secondary(t!("debugger.setup.show"))
            };
            let clicked = ui.add(button.toolbar()).clicked();
            let text = if writes {
                t!("debugger.setup.can_write")
            } else {
                t!("debugger.setup.can_show")
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let text = RichText::new(text).size(text::SMALL).color(pal().muted);
                ui.add(Label::new(text).wrap());
            });
            clicked.then_some(Wish::Change)
        })
        .inner
    })
}

/// What the person has to do.
fn steps_card(ui: &mut Ui, steps: &Steps) -> Option<Wish> {
    let mut wish = None;
    card(ui, |ui| {
        title_row(
            ui,
            &steps.title,
            |_| {},
            |ui| {
                let about = RichText::new(&steps.about).size(text::SMALL);
                ui.add(Label::new(about.color(pal().muted)).truncate());
            },
        );
        divider(ui);
        padded(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            for (index, step) in steps.steps.iter().enumerate() {
                let text = if steps.steps.len() > 1 {
                    format!("{}.  {}", index + 1, step.text)
                } else {
                    step.text.clone()
                };
                ui.add(Label::new(RichText::new(text).size(text::BODY)).wrap());
                if !step.code.is_empty() {
                    ui.push_id(index, |ui| code_block(ui, &step.code));
                }
                if !step.command.is_empty() {
                    ui.push_id((index, "command"), |ui| code_block(ui, &step.command));
                    let run = ActionButton::secondary(t!("debugger.setup.run"));
                    if ui.add(run.icon(MenuIcon::Play).toolbar()).clicked() {
                        wish = Some(Wish::Terminal(step.command.clone()));
                    }
                }
            }
            if !steps.note.is_empty() {
                let note = RichText::new(&steps.note).size(text::SMALL);
                ui.add(Label::new(note.color(pal().muted)).wrap());
            }
        });
    });
    wish
}

/// Lines to copy. The names of settings have the color that they have in the editor.
fn code_block(ui: &mut Ui, code: &str) {
    let border = Stroke::new(1.0_f32, pal().line);
    let frame = Frame::new().fill(pal().side).stroke(border);
    let frame = frame
        .corner_radius(8)
        .inner_margin(Margin::symmetric(14, 10));
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        let format = |ink: Color32| TextFormat::simple(FontId::monospace(text::SMALL), ink);
        let mut job = LayoutJob::default();
        for (index, line) in code.trim_end().lines().enumerate() {
            if index > 0 {
                job.append("\n", 0.0, format(pal().ink));
            }
            let plain = |name: &str| {
                name.chars()
                    .all(|it| it.is_alphanumeric() || "._".contains(it))
            };
            match line.split_once(" = ").filter(|(name, _)| plain(name)) {
                _ if line.starts_with(';') => job.append(line, 0.0, format(pal().comment)),
                Some((name, value)) => {
                    job.append(name, 0.0, format(pal().blue));
                    job.append(&format!(" = {value}"), 0.0, format(pal().ink));
                }
                None => job.append(line, 0.0, format(pal().ink)),
            }
        }
        job.wrap.max_width = ui.available_width() - control::ROW;
        ui.add(Label::new(job).selectable(true).wrap());
    });
    let size = vec2(control::ROW, control::ROW);
    let corner = shown.response.rect.right_top() + vec2(-control::ROW - 6.0, 6.0);
    let copy = IconButton::new(MenuIcon::Copy, t!("debugger.setup.copy")).row();
    let id = ui.scope_id().with(("copy", code));
    let place = Rect::from_min_size(corner, size);
    if copy.show_at(ui, id, place).clicked() {
        ui.copy_text(code.to_owned());
    }
}

fn field_row(ui: &mut Ui, field: &Field, text: &mut String, problem: Option<&str>) {
    let label = match field.kind {
        FieldKind::Port => t!("debugger.setup.port"),
        FieldKind::Key => t!("debugger.setup.key"),
        FieldKind::Address => t!("debugger.setup.address"),
        FieldKind::Adapter => t!("debugger.setup.command"),
    };
    let hint = match problem {
        Some(problem) => Hint::state(problem, pal().error),
        None => Hint::quiet(&field.hint),
    };
    hint_row(ui, &label, Some(hint), control::HEIGHT, |ui| {
        let width = FIELD.min(ui.available_width() * 0.6);
        let edit = TextField::new(text).name(&*label).width(width);
        let response = ui.add(edit.hint(&field.example).invalid(problem.is_some()));
        if let Some(problem) = problem {
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_description(problem));
        }
    });
}

/// The check that opens the page, and how it went.
fn visit_row(ui: &mut Ui, ready: bool, visit: &Visit) -> Option<Wish> {
    let label = t!("debugger.setup.page");
    let about = if ready {
        t!("debugger.setup.page.about")
    } else {
        t!("debugger.setup.page.no_address")
    };
    let waits = matches!(visit, Visit::Opening | Visit::Waiting { .. });
    let mut wish = None;
    setting_row(ui, &label, Some(&about), control::HEIGHT, |ui| {
        let button = ActionButton::secondary(t!("debugger.setup.page.button"));
        let button = button.icon(MenuIcon::OpenElsewhere).enabled(ready);
        if ui.add(button.busy(waits)).clicked() {
            wish = Some(Wish::Visit);
        }
    });
    let message = match visit {
        Visit::Nobody => Message::warning(t!("debugger.setup.page.nobody")),
        Visit::Failed(error) => Message::error(error),
        Visit::Stranger(path) => {
            let text = t!("debugger.setup.page.stranger", path = path);
            let targets = ActionButton::secondary(t!("debug_panel.stranger.mine"));
            Message::warning(text).action(targets.toolbar())
        }
        _ => return wish,
    };
    ui.add_space(12.0);
    if message.show(ui) {
        wish = Some(Wish::Targets);
    }
    ui.add_space(12.0);
    wish
}
