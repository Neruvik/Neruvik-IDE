//! The panel Tasks: what works in the background, grouped by what it needs from the person, and
//! the plans. A task and a plan open in tabs of their own.

mod new;
mod plan;
mod state;
mod task;
#[cfg(test)]
mod tests;

use crate::button::{ActionButton, paint_spinner};
use crate::chrome::text_cell;
use crate::empty_state::{EmptyState, open_project};
use crate::list_row::ListRow;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::section::SectionHeader;
use crate::specs;
use crate::tabs::{self, Tab, TabStrip};
use crate::tasks::{Action, Group, Task};
use crate::theme::{control, row, text};
use crate::tools::Tool;
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{App, Context, Sidebar, Ui, pal, usage};
use egui::{FontId, Rect, Response, Sense, UiBuilder, pos2, vec2};
use std::path::PathBuf;

/// The line at the bottom of the panel.
const FOOT: f32 = 36.0;

/// A plan as the list shows it.
struct Listed {
    file: PathBuf,
    title: String,
    done: usize,
    all: usize,
}

impl App {
    pub(crate) fn specs_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let finished: Vec<u64> = self
            .tasks
            .tasks
            .iter()
            .filter(|task| task.state.finished())
            .map(|task| task.id)
            .collect();
        let mut clear = false;
        self.sidebar_header_with(
            ui,
            Sidebar::Specs,
            &t!("specs.panel.title"),
            |_| {},
            |ui| {
                let none = finished
                    .is_empty()
                    .then(|| t!("tasks_panel.clear_finished.none").into_owned());
                let item = Item::new(t!("tasks_panel.clear_finished")).unless(none);
                clear = item.chosen(ui);
                menu::separator(ui);
            },
        );
        if clear {
            for id in finished {
                self.task_action(id, Action::Remove, ctx);
            }
        }
        if self.workspace.is_none() {
            if open_project(ui) {
                self.pick_project(ui.ctx());
            }
            return;
        }
        let plans = self.listed_plans();
        let tabs = [
            Tab::new(false, t!("tasks_panel.background")).count(self.tasks.tasks.len()),
            Tab::new(true, t!("tasks_panel.plans")).count(plans.len()),
        ];
        let strip = TabStrip::new(t!("specs.panel.title"), tabs);
        let shown = strip.show(ui, &mut self.specs.shown);
        ui.add_space(8.0);
        tabs::panel(ui, shown.selected, |ui| {
            if self.specs.shown {
                self.plan_list(ui, &plans);
            } else {
                self.task_list(ui);
            }
        });
    }

    fn task_list(&mut self, ui: &mut Ui) {
        if wide_button(ui, &t!("tasks_panel.new")) {
            self.tasks.adding = true;
        }
        ui.add_space(6.0);
        if let Some(notice) = &self.tasks.notice {
            Message::warning(notice).show(ui);
            ui.add_space(6.0);
        }
        let whole = ui.available_rect_before_wrap();
        let (list, foot) = whole.split_top_bottom_at_y(whole.bottom() - FOOT);
        let mut inner = ui.new_child(UiBuilder::new().max_rect(list));
        let open = if self.tasks.tasks.is_empty() {
            EmptyState::new(MenuIcon::List, t!("tasks_panel.empty"))
                .about(t!("tasks_panel.empty.about"))
                .show(&mut inner);
            None
        } else {
            self.task_rows(&mut inner)
        };
        self.task_foot(ui, foot);
        ui.allocate_rect(whole, Sense::hover());
        if let Some(id) = open {
            self.show_tool(Tool::Task(id));
        }
    }

    fn task_rows(&self, ui: &mut Ui) -> Option<u64> {
        let chosen = match self.tool {
            Some(Tool::Task(id)) => Some(id),
            _ => None,
        };
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("background-tasks")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for group in Group::ALL {
                    let tasks: Vec<&Task> = self
                        .tasks
                        .tasks
                        .iter()
                        .filter(|task| task.group() == group)
                        .collect();
                    if tasks.is_empty() {
                        continue;
                    }
                    let header = SectionHeader::new(state::group_title(group)).count(tasks.len());
                    header.fold(ui, ("task-group", group as u8), true, |ui| {
                        for task in tasks {
                            if task_row(ui, task, chosen == Some(task.id)).clicked() {
                                open = Some(task.id);
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        open
    }

    /// How many agents work at once, and what they cost today.
    fn task_foot(&self, ui: &Ui, rect: Rect) {
        let line = egui::Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(rect.x_range(), rect.top(), line);
        let limit = crate::i18n::plural("tasks_panel.at_once", self.tasks_limit());
        let small = || FontId::proportional(text::SMALL);
        let today = t!(
            "tasks_panel.today",
            cost = usage::dollars(self.usage_today.cost)
        );
        let today = ui
            .painter()
            .layout_no_wrap(today.into_owned(), small(), pal().muted);
        let end = rect.right() - 4.0 - today.size().x;
        let room = (rect.left() + 4.0, end - rect.left() - 12.0);
        text_cell(ui, rect, room, (&limit, small(), pal().muted));
        let at = pos2(end, rect.center().y - today.size().y / 2.0);
        ui.painter().galley(at, today, pal().muted);
    }

    fn listed_plans(&mut self) -> Vec<Listed> {
        let files = self.spec_files();
        files
            .into_iter()
            .map(|file| {
                let text = self.spec_text(&file).unwrap_or_default();
                let tasks = specs::tasks(&text);
                Listed {
                    title: self.specs.title_of(&file),
                    done: tasks.iter().filter(|task| task.done).count(),
                    all: tasks.len(),
                    file,
                }
            })
            .collect()
    }

    fn plan_list(&mut self, ui: &mut Ui, plans: &[Listed]) {
        if wide_button(ui, &t!("specs.new.button")) {
            self.specs.new = Some(specs::New::default());
        }
        ui.add_space(6.0);
        if plans.is_empty() {
            EmptyState::new(MenuIcon::List, t!("specs.list.empty"))
                .about(t!("specs.new.intro"))
                .show(ui);
            return;
        }
        let chosen = match self.tool {
            Some(Tool::Plan(at)) => self.specs.opened(at).map(std::path::Path::to_path_buf),
            _ => None,
        };
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("plans")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for plan in plans {
                    let chosen = chosen.as_ref() == Some(&plan.file);
                    if plan_row(ui, plan, chosen).clicked() {
                        open = Some(plan.file.clone());
                    }
                }
            });
        if let Some(file) = open {
            self.open_plan(&file);
        }
    }

    /// The dialogs of the panel, which also the pages open.
    pub(crate) fn tasks_dialogs(&mut self, ctx: &Context) {
        self.new_tasks_dialog(ctx);
        self.new_plan_dialog(ctx);
        self.discard_task_dialog(ctx);
    }
}

/// The main action of a list, across the panel.
fn wide_button(ui: &mut Ui, label: &str) -> bool {
    let button = ActionButton::primary(label).icon(MenuIcon::Plus);
    ui.add(button.min_width(ui.available_width())).clicked()
}

/// The two lines of a row: a name, and below it something about it, with a note at the right.
fn two_lines(
    ui: &Ui,
    rect: Rect,
    (name, ink): (&str, egui::Color32),
    (about, color): (&str, egui::Color32),
    note: &str,
) -> bool {
    let (left, right) = (rect.left() + 32.0, rect.right() - 8.0);
    let line = |top: f32| {
        let top = rect.top() + top;
        Rect::from_x_y_ranges(rect.x_range(), top..=top + 18.0)
    };
    let body = FontId::proportional(text::BODY);
    let cut = text_cell(ui, line(5.0), (left, right - left), (name, body, ink));
    let small = || FontId::proportional(text::SMALL);
    let note = ui
        .painter()
        .layout_no_wrap(note.to_owned(), small(), pal().muted);
    let below = line(23.0);
    let end = right - note.size().x;
    let at = pos2(end, below.center().y - note.size().y / 2.0);
    ui.painter().galley(at, note, pal().muted);
    let room = (left, end - left - 8.0);
    text_cell(ui, below, room, (about, small(), color)) || cut
}

fn task_row(ui: &mut Ui, task: &Task, chosen: bool) -> Response {
    let look = ListRow::new().height(row::TALL).selected(chosen);
    let (label, color) = state::label(task);
    let (rect, response) = look.show(ui, &format!("{}, {label}", task.title));
    state::mark(ui, pos2(rect.left() + 16.0, rect.top() + 14.0), task);
    let about = match state::remark(task) {
        Some(remark) => format!("{label} \u{b7} {remark}"),
        None => label,
    };
    let cost = if task.cost > 0.0 {
        usage::dollars(task.cost)
    } else {
        String::new()
    };
    if two_lines(ui, rect, (&task.title, look.ink()), (&about, color), &cost) {
        return response.on_hover_text(format!("{}\n{about}", task.title));
    }
    response
}

fn plan_row(ui: &mut Ui, plan: &Listed, chosen: bool) -> Response {
    let look = ListRow::new().height(row::TALL).selected(chosen);
    let count = t!("specs.count", done = plan.done, all = plan.all);
    let (rect, response) = look.show(ui, &format!("{}, {count}", plan.title));
    let icon = Rect::from_center_size(
        pos2(rect.left() + 16.0, rect.top() + 14.0),
        vec2(control::ICON, control::ICON),
    );
    let ink = if chosen { look.ink() } else { pal().muted };
    menu_icons::paint(ui, icon, MenuIcon::List, ink);
    let cut = two_lines(
        ui,
        rect,
        (&plan.title, look.ink()),
        ("", pal().muted),
        &count,
    );
    let track = Rect::from_min_max(
        pos2(rect.left() + 32.0, rect.top() + 30.0),
        pos2(
            (rect.right() - 60.0).max(rect.left() + 32.0),
            rect.top() + 34.0,
        ),
    );
    progress(ui, track, plan.done, plan.all);
    if cut {
        return response.on_hover_text(&plan.title);
    }
    response
}

/// How far something is, as a line.
fn progress(ui: &Ui, track: Rect, done: usize, all: usize) {
    let round = track.height() / 2.0;
    ui.painter().rect_filled(track, round, pal().line);
    if done > 0 {
        let part = done as f32 / all.max(1) as f32;
        let filled = track.with_max_x(track.left() + track.width() * part);
        ui.painter().rect_filled(filled, round, pal().green);
    }
}

/// A spinner or an icon in the middle of a place, as high as a line.
fn paint_icon(ui: &Ui, at: egui::Pos2, icon: Option<MenuIcon>, color: egui::Color32) {
    match icon {
        Some(icon) => {
            let place = Rect::from_center_size(at, vec2(control::ICON, control::ICON));
            menu_icons::paint(ui, place, icon, color);
        }
        None => paint_spinner(ui, at, color),
    }
}
