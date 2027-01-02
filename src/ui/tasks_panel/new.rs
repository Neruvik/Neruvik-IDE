//! The dialogs for new tasks, a new plan, and the question before work is thrown away.

use crate::button::{ActionButton, IconButton};
use crate::dialog::{Answer, Confirm, Form, PADDING, Surface, footer, from_right, heading};
use crate::number_field::NumberField;
use crate::radio::Radio;
use crate::tasks::{self, Action, Outcome};
use crate::text_field::TextField;
use crate::theme::text;
use crate::{App, Context, RichText, Ui, pal, workspace};
use egui::{Align, Id, Key, Layout, Margin, Modifiers, Stroke};

const WIDTH: f32 = 520.0;

/// What came of a dialog: closed, or done.
#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Close,
    Add,
}

/// The title of a dialog with its button that closes, and a line that says what it is about.
fn head(ui: &mut Ui, title: &str, about: &str) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        heading(ui, title);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = ui.add(IconButton::close(t!("common.close"))).clicked();
        });
    });
    ui.add(egui::Label::new(RichText::new(about).color(pal().muted)).wrap());
    ui.add_space(12.0);
    close
}

/// The bottom row: the keys that do the same, and the two buttons.
fn foot(ui: &mut Ui, (keys, action): (&str, &str), ready: bool) -> Option<Ends> {
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().top(), line);
    let mut ends = None;
    footer(ui, |ui| {
        let keys = RichText::new(keys).size(text::SMALL).color(pal().muted);
        ui.label(keys);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for adds in from_right(ui.ctx(), [true, false]) {
                let button = if adds {
                    ActionButton::primary(action).enabled(ready)
                } else {
                    ActionButton::secondary(t!("common.cancel"))
                };
                if ui.add(button).clicked() {
                    ends = Some(if adds { Ends::Add } else { Ends::Close });
                }
            }
        });
    });
    let sent = ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
    if sent && ready {
        ends = Some(Ends::Add);
    }
    ends
}

fn inside(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let margin = Margin::same(PADDING);
    egui::Frame::new().inner_margin(margin).show(ui, contents);
}

fn keys(ui: &Ui) -> String {
    let keys = egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
    ui.ctx().format_shortcut(&keys)
}

impl App {
    pub(super) fn new_tasks_dialog(&mut self, ctx: &Context) {
        if !self.tasks.adding || self.workspace.is_none() {
            return;
        }
        let title = t!("tasks_panel.new");
        let surface = Surface::new("new-tasks", WIDTH)
            .name(title.clone())
            .flush()
            .sticky();
        let mut limit = self.tasks_limit();
        let before = limit;
        let ends = surface.show(ctx, Ends::Close, |ui, form| {
            let mut close = false;
            ui.spacing_mut().item_spacing.y = 0.0;
            inside(ui, |ui| {
                close = head(ui, &title, &t!("tasks_panel.new.about"));
                self.new_tasks_form(ui, form, &mut limit);
            });
            let count = tasks::parse_list(&self.tasks.paste).len();
            let action = match count {
                0 => t!("tasks_panel.queue").into_owned(),
                count => crate::i18n::plural("tasks_panel.queue_some", count),
            };
            let hint = t!("tasks_panel.new.keys", keys = keys(ui));
            foot(ui, (&hint, &action), count > 0).or(close.then_some(Ends::Close))
        });
        if limit != before {
            self.set_tasks_parallel(limit);
        }
        match ends {
            // What was typed stays for the next time.
            Some(Ends::Close) => self.tasks.adding = false,
            Some(Ends::Add) => {
                let lines = tasks::parse_list(&std::mem::take(&mut self.tasks.paste));
                let tasks = lines.into_iter().map(|line| {
                    let request = tasks::request(&line);
                    (line, request, None)
                });
                self.queue_tasks(tasks.collect());
                self.tasks.adding = false;
            }
            None => {}
        }
    }

    fn new_tasks_form(&mut self, ui: &mut Ui, form: &mut Form, limit: &mut usize) {
        let field = TextField::new(&mut self.tasks.paste)
            .id(Id::unique("new-tasks-list"))
            .rows(5)
            .name(t!("tasks_panel.paste"))
            .hint(t!("tasks_panel.paste.hint"));
        let field = ui.add(field);
        form.first(&field);
        ui.add_space(16.0);
        let title = t!("tasks_panel.outcome.title");
        strong(ui, &title);
        ui.add_space(6.0);
        Radio::new(&*title)
            .option(
                Outcome::Merge,
                t!("tasks_panel.outcome.merge"),
                t!("tasks_panel.outcome.merge.about"),
            )
            .option(
                Outcome::PullRequest,
                t!("tasks_panel.outcome.pr"),
                t!("tasks_panel.outcome.pr.about"),
            )
            .show(ui, &mut self.tasks.outcome);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let label = t!("tasks_panel.parallel.label");
            strong(ui, &label);
            NumberField::new(&*label, 1..=tasks::MAX_PARALLEL, 1).show(ui, limit);
            let about = RichText::new(t!("tasks_panel.parallel.about"));
            ui.label(about.size(text::SMALL).color(pal().muted));
        });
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

    pub(super) fn new_plan_dialog(&mut self, ctx: &Context) {
        let Some(mut new) = self.specs.new.take() else {
            return;
        };
        let title = t!("specs.new.button");
        let surface = Surface::new("new-plan", WIDTH)
            .name(title.clone())
            .flush()
            .sticky();
        let ends = surface.show(ctx, Ends::Close, |ui, form| {
            let mut close = false;
            ui.spacing_mut().item_spacing.y = 0.0;
            inside(ui, |ui| {
                close = head(ui, &title, &t!("specs.new.intro"));
                let label = t!("specs.new.name");
                strong(ui, &label);
                ui.add_space(6.0);
                let field = TextField::new(&mut new.title)
                    .id(Id::unique("new-plan-name"))
                    .name(&*label);
                let field = ui.add(field.hint(t!("specs.new.hint")));
                form.first(&field);
                ui.add_space(12.0);
                let label = t!("specs.goal");
                strong(ui, &label);
                ui.add_space(6.0);
                let field = TextField::new(&mut new.goal)
                    .id(Id::unique("new-plan-goal"))
                    .rows(4)
                    .name(&*label);
                ui.add(field.hint(t!("specs.new.goal.hint")));
            });
            let hint = t!("specs.new.keys", keys = keys(ui));
            let ready = !new.title.trim().is_empty();
            foot(ui, (&hint, &t!("specs.new.create")), ready).or(close.then_some(Ends::Close))
        });
        match ends {
            Some(Ends::Close) => {}
            Some(Ends::Add) => self.create_spec(&new),
            None => self.specs.new = Some(new),
        }
    }

    pub(super) fn discard_task_dialog(&mut self, ctx: &Context) {
        let Some(id) = self.tasks.discarding else {
            return;
        };
        let Some(task) = self.tasks.find(id) else {
            self.tasks.discarding = None;
            return;
        };
        let title = t!("tasks_panel.discard.confirm");
        let confirm = Confirm::new("discard-task", title, t!("tasks_panel.discard.start"));
        let about = t!("tasks_panel.discard.about", title = task.title);
        let answer = confirm.danger().show(ctx, |ui| {
            ui.label(&*about);
        });
        if let Some(answer) = answer {
            self.tasks.discarding = None;
            if answer == Answer::Confirm {
                self.task_action(id, Action::Discard, ctx);
            }
        }
    }
}

fn strong(ui: &mut Ui, label: &str) {
    let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
    let label = egui::text::LayoutJob::single_section(label.to_owned(), format);
    ui.label(label);
}
