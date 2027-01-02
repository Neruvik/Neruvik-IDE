//! The page of a plan: its goal, and its tasks with how far each one is. All of it is in the
//! Markdown file of the plan; the page changes single lines of it.

use super::state;
use super::task::{page_title, small, title_bar};
use crate::button::{ActionButton, IconButton};
use crate::card::Card;
use crate::checkbox::Checkbox;
use crate::empty_state::EmptyState;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::preview::{Around, Pressed};
use crate::specs::{self, Task, TaskRef, background_item};
use crate::text_field::TextField;
use crate::theme::{control, radius, text};
use crate::tools::Tool;
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use crate::{App, Context, RichText, Ui, language, pal};
use egui::{Align, Id, Key, Layout, Margin, Rect, Sense, Stroke, UiBuilder, pos2, vec2};
use std::path::{Path, PathBuf};

const ROW: f32 = 40.0;

/// What was pressed on the page.
enum Click {
    Edit,
    Plan,
    /// Every task that is open and not on the board yet.
    All,
    Mark(usize),
    Here(usize),
    Background(usize),
    Remove(usize),
    /// Move the task at this line before the one at another line, or below the last.
    Move(usize, Option<usize>),
    /// Move a task by so many places.
    Shift(usize, isize),
    Add(String),
    /// Show the task that carries this one out.
    Board(u64),
}

/// What is known about a task of the plan besides its text.
enum Now {
    Open,
    Done,
    /// The agent does it in the project, or its tests run.
    Here,
    /// It is on the board.
    Board(u64),
}

impl App {
    pub(crate) fn plan_page(&mut self, ui: &mut Ui, at: usize, ctx: &Context) {
        let Some(spec) = self.specs.opened(at).map(Path::to_path_buf) else {
            return;
        };
        let Some(text) = self.spec_text(&spec) else {
            let path = spec.display().to_string();
            EmptyState::failed(t!("specs.missing")).about(path).show(ui);
            return;
        };
        let list = specs::tasks(&text);
        let now: Vec<Now> = list.iter().map(|task| self.now(&spec, task)).collect();
        let waiting = now.iter().filter(|now| matches!(now, Now::Open)).count();
        let mut click = None;
        ui.push_id(("plan-page", at), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            click = self.plan_head(ui, &spec, waiting);
            let area = egui::ScrollArea::vertical().auto_shrink([false, false]);
            area.show(ui, |ui| {
                let margin = Margin {
                    top: 4,
                    bottom: 24,
                    ..Margin::symmetric(24, 0)
                };
                egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.plan_goal(ui, &text);
                    self.plan_tasks_head(ui, &list);
                    click = self.plan_tasks(ui, &list, &now).or(click.take());
                    Message::info(t!("specs.about_file.text"))
                        .title(t!("specs.about_file"))
                        .show(ui);
                });
            });
        });
        if let Some(click) = click {
            self.plan_click(click, &spec, (&text, &list, &now), ctx);
        }
    }

    fn now(&self, spec: &Path, task: &Task) -> Now {
        let source = reference(spec, task);
        if self.task_busy(&task.text) {
            Now::Here
        } else if let Some(item) = self.tasks.of(&source)
            && (task.done || self.tasks.has(&source))
            && item.state.finished() == task.done
        {
            Now::Board(item.id)
        } else if task.done {
            Now::Done
        } else {
            Now::Open
        }
    }

    fn plan_idle(&self) -> bool {
        self.agent_job.is_none() && self.fix.is_none()
    }

    fn plan_head(&self, ui: &mut Ui, spec: &Path, waiting: usize) -> Option<Click> {
        let mut click = None;
        let title = self.specs.title_of(spec);
        // With less room these two are only icons.
        let roomy = ui.available_width() >= 700.0;
        title_bar(
            ui,
            |ui| page_title(ui, &title, 0.0),
            |ui| {
                let path = RichText::new(spec.display().to_string()).monospace();
                let path = path.size(text::SMALL).color(pal().muted);
                ui.add(egui::Label::new(path).truncate());
            },
            |ui| {
                let label = match waiting {
                    0 => t!("specs.all_background").into_owned(),
                    n => crate::i18n::plural("specs.run_background", n),
                };
                let all = ActionButton::primary(label).icon(MenuIcon::Play);
                let all = ui.add(all.enabled(waiting > 0));
                if all
                    .on_hover_text(t!("specs.all_background.tooltip"))
                    .clicked()
                {
                    click = Some(Click::All);
                }
                for (name, icon, hint, enabled, action) in [
                    (
                        t!("specs.plan_again"),
                        MenuIcon::Agent,
                        t!("specs.plan.tooltip"),
                        self.plan_idle(),
                        Click::Plan,
                    ),
                    (
                        t!("specs.edit"),
                        MenuIcon::Pencil,
                        t!("specs.edit.tooltip"),
                        true,
                        Click::Edit,
                    ),
                ] {
                    let response = if roomy {
                        ui.add(ActionButton::secondary(name).icon(icon).enabled(enabled))
                    } else {
                        ui.add(IconButton::new(icon, name).normal().enabled(enabled))
                    };
                    if response.on_hover_text(hint).clicked() {
                        click = Some(action);
                    }
                }
            },
        );
        click
    }

    fn plan_goal(&mut self, ui: &mut Ui, text: &str) {
        let goal = specs::goal(text);
        if goal.is_empty() {
            return;
        }
        let workspace = self.workspace.as_ref();
        let around = Around {
            syntax: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            root: workspace.map(crate::Workspace::root),
            files: workspace.map_or(&[], |workspace| &workspace.files),
            insert: false,
        };
        let mut pressed = None;
        Card::new().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            strong(ui, &t!("specs.goal"), text::BODY);
            // Longer lines are hard to read.
            ui.set_max_width(ui.available_width().min(720.0));
            pressed = self.specs.goal.show(ui, &mut self.markdown, &goal, &around);
        });
        if let Some(Pressed::Open(place)) = pressed {
            let at = language::Position {
                line: place.line.saturating_sub(1),
                character: place.column.saturating_sub(1),
            };
            self.open_at(&place.file, at);
        }
    }

    /// The title of the list with how far it is, and whether tasks are checked.
    fn plan_tasks_head(&mut self, ui: &mut Ui, list: &[Task]) {
        let run = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.runs.get(self.task))
            .map(|config| config.name.clone());
        let done = list.iter().filter(|task| task.done).count();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            strong(ui, &t!("specs.panel.title"), text::HEADING);
            let count = t!("specs.count", done = done, all = list.len());
            ui.label(RichText::new(count).color(pal().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(run) = run {
                    let label = t!("specs.verify", run = run);
                    let verify = ui.add(Checkbox::new(&mut self.specs.verify, label));
                    verify.on_hover_text(t!("specs.verify.tooltip"));
                } else {
                    ui.label(small(t!("specs.verify.none")));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let size = vec2(ui.available_width().clamp(0.0, 200.0), 5.0);
                    let (track, _) = ui.allocate_exact_size(size, Sense::hover());
                    super::progress(ui, track, done, list.len());
                });
            });
        });
    }

    fn plan_tasks(&mut self, ui: &mut Ui, list: &[Task], now: &[Now]) -> Option<Click> {
        let first = list
            .iter()
            .zip(now)
            .find(|(_, now)| matches!(now, Now::Open));
        let known = |line: &usize| list.iter().any(|task| task.line == *line);
        let chosen = self
            .specs
            .at
            .filter(known)
            .or(first.map(|(task, _)| task.line));
        let mut click = None;
        Card::new().flush().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if list.is_empty() {
                let plan = ActionButton::secondary(t!("specs.plan_first"));
                let empty = EmptyState::new(MenuIcon::List, t!("specs.tasks.empty"));
                let empty = empty.about(t!("specs.tasks.empty.about")).inline();
                if empty.action(plan.enabled(self.plan_idle())).show(ui) {
                    click = Some(Click::Plan);
                }
                rule(ui);
            }
            let mut places = Vec::new();
            let mut dragged = None;
            for (index, (task, now)) in list.iter().zip(now).enumerate() {
                let size = vec2(ui.available_width(), ROW);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                places.push((task.line, rect));
                let chosen = chosen == Some(task.line);
                let (pressed, drag) = self.plan_row(ui, rect, (index, task), now, chosen);
                click = pressed.or(click.take());
                dragged = drag.or(dragged);
                rule(ui);
            }
            if let Some((line, ended)) = dragged {
                let to = drop_at(ui, &places, ended);
                if ended && let Some(to) = to {
                    let before = list.get(to).map(|task| task.line);
                    click = Some(Click::Move(line, before));
                }
            }
            egui::Frame::new().inner_margin(6.0).show(ui, |ui| {
                click = self.new_task(ui).or(click.take());
            });
        });
        click
    }

    /// A task with its state, and in the chosen row what can be done with it. Also the line of the
    /// one that is dragged, and whether it was let go.
    fn plan_row(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        (index, task): (usize, &Task),
        now: &Now,
        chosen: bool,
    ) -> (Option<Click>, Option<(usize, bool)>) {
        let mut click = None;
        let id = ui.scope_id().with(("plan-task", task.line));
        let row = ui.interact(rect, id, Sense::click());
        let board = match now {
            Now::Board(id) => self.tasks.find(*id),
            _ => None,
        };
        let (about, color) = match (now, board) {
            (_, Some(item)) => {
                let (label, color) = state::label(item);
                let remark = state::remark(item);
                let remark = remark.map_or_default(|remark| format!(" \u{b7} {remark}"));
                (format!("{label}{remark}"), color)
            }
            (Now::Here, _) => (t!("specs.task.here").into_owned(), pal().accent),
            (Now::Done, _) => (t!("specs.task.done").into_owned(), pal().muted),
            _ => (String::new(), pal().muted),
        };
        let spoken = if about.is_empty() {
            task.text.clone()
        } else {
            format!("{}, {about}", task.text)
        };
        row.widget_info(|| {
            let role = egui::Role::Button;
            egui::WidgetInfo::selected(role, true, chosen, &spoken)
        });
        if row.hovered() || row.gained_focus() {
            self.specs.at = Some(task.line);
        }
        if chosen {
            let fill = pal().accent.gamma_multiply(0.07);
            ui.painter().rect_filled(rect, 0.0, fill);
        }
        crate::button::focus_ring_in(ui, &row, rect.shrink(1.0), radius::SMALL);
        if row.clicked()
            && let Now::Board(id) = now
        {
            click = Some(Click::Board(*id));
        }
        let y = rect.center().y;
        let at = pos2(rect.left() + 38.0, y);
        match (now, board) {
            (_, Some(item)) => state::mark(ui, at, item),
            (Now::Here, _) => super::paint_icon(ui, at, None, pal().accent),
            _ => {
                let square = Rect::from_center_size(at, vec2(24.0, 24.0));
                if tick(ui, id.with("done"), square, task) {
                    click = Some(Click::Mark(index));
                }
            }
        }
        let mut right = rect.right() - 12.0;
        if chosen && matches!(now, Now::Open | Now::Done) {
            let (left, pressed) = self.task_buttons(ui, rect, (index, task), now);
            right = left;
            click = pressed.or(click);
        } else if !about.is_empty() {
            let small = egui::FontId::proportional(text::SMALL);
            let about = crate::chrome::cut_text(ui, &about, rect.width() / 2.0, small, color);
            right -= about.size().x;
            parts::paint_text(ui, &about, right, y);
        }
        let ink = if task.done { pal().muted } else { pal().ink };
        let left = rect.left() + 58.0;
        let font = egui::FontId::proportional(text::BODY);
        let place = (left, right - left - 12.0);
        if crate::chrome::text_cell(ui, rect, place, (&task.text, font, ink)) {
            row.on_hover_text(&task.text);
        }
        let drag = chosen.then(|| handle(ui, id.with("move"), rect, task));
        (click, drag.flatten())
    }

    /// The buttons of a row from the right. Gives where they begin.
    fn task_buttons(
        &self,
        ui: &mut Ui,
        rect: Rect,
        (index, task): (usize, &Task),
        now: &Now,
    ) -> (f32, Option<Click>) {
        let mut click = None;
        let builder = UiBuilder::new()
            .max_rect(rect.with_max_x(rect.right() - 8.0))
            .layout(Layout::right_to_left(Align::Center));
        let mut ui = ui.new_child(builder);
        ui.spacing_mut().item_spacing.x = 6.0;
        let more = IconButton::new(MenuIcon::Dots, t!("specs.task.more", task = task.text));
        let more = ui.add(more.row());
        menu::below(&more).show(|ui| {
            let mark = if task.done {
                t!("specs.task.reopen")
            } else {
                t!("specs.task.mark")
            };
            if Item::new(mark).icon(MenuIcon::Check).chosen(ui) {
                click = Some(Click::Mark(index));
            }
            menu::separator(ui);
            for (label, icon, by) in [
                (t!("specs.task.up"), MenuIcon::ArrowUp, -1),
                (t!("specs.task.down"), MenuIcon::ArrowDown, 1),
            ] {
                if Item::new(label).icon(icon).chosen(ui) {
                    click = Some(Click::Shift(index, by));
                }
            }
            menu::separator(ui);
            let remove = Item::new(t!("specs.task.remove")).icon(MenuIcon::Trash);
            if remove.danger().chosen(ui) {
                click = Some(Click::Remove(index));
            }
        });
        if matches!(now, Now::Open) {
            let here = ActionButton::primary(t!("specs.task.run_here")).row();
            let here = ui.add(here.enabled(self.plan_idle()));
            if here
                .on_hover_text(t!("specs.task.execute.tooltip"))
                .clicked()
            {
                click = Some(Click::Here(index));
            }
            let behind = ActionButton::secondary(t!("specs.task.in_background")).row();
            if ui
                .add(behind)
                .on_hover_text(t!("specs.task.background.tooltip"))
                .clicked()
            {
                click = Some(Click::Background(index));
            }
        }
        (ui.min_rect().left(), click)
    }

    /// The field below the list. Enter adds the task and keeps the field for the next one.
    fn new_task(&mut self, ui: &mut Ui) -> Option<Click> {
        let field = TextField::new(&mut self.specs.task)
            .id(Id::unique("plan-new-task"))
            .icon(MenuIcon::Plus)
            .name(t!("specs.task.new"))
            .hint(t!("specs.task.new"));
        let field = ui.add(field);
        let enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if !enter || self.specs.task.trim().is_empty() {
            return None;
        }
        field.request_focus();
        Some(Click::Add(std::mem::take(&mut self.specs.task)))
    }

    fn plan_click(
        &mut self,
        click: Click,
        spec: &Path,
        (text, list, now): (&str, &[Task], &[Now]),
        ctx: &Context,
    ) {
        match click {
            Click::Edit => self.open_tab(spec),
            Click::Plan => self.plan_with_agent(spec, text, ctx),
            Click::All => {
                let open = list.iter().zip(now);
                let open = open.filter(|(_, now)| matches!(now, Now::Open));
                let tasks = open.map(|(task, _)| background_item(spec, text, task));
                self.queue_tasks(tasks.collect());
            }
            Click::Mark(index) => {
                self.mark_spec_task(&reference(spec, &list[index]), !list[index].done);
            }
            Click::Here(index) => self.run_spec_task(reference(spec, &list[index]), text, ctx),
            Click::Background(index) => {
                self.queue_tasks(vec![background_item(spec, text, &list[index])]);
            }
            Click::Remove(index) => {
                self.write_spec(spec, &specs::remove(text, list[index].line));
            }
            Click::Move(line, before) => {
                self.write_spec(spec, &specs::move_task(text, line, before));
                self.specs.at = None;
            }
            Click::Shift(index, by) => {
                let before = before(list, index, index.saturating_add_signed(by));
                let line = list[index].line;
                self.write_spec(spec, &specs::move_task(text, line, before));
                self.specs.at = None;
            }
            Click::Add(task) => {
                let new = std::slice::from_ref(&task);
                if !self.write_spec(spec, &specs::add_tasks(text, new)) {
                    // Such as while the file has changes that are not saved.
                    self.specs.task = task;
                }
            }
            Click::Board(id) => self.show_tool(Tool::Task(id)),
        }
    }
}

fn reference(spec: &Path, task: &Task) -> TaskRef {
    TaskRef {
        spec: PathBuf::from(spec),
        line: task.line,
        text: task.text.clone(),
    }
}

/// The line before which the task at `index` goes to be the one at `to`: none is below the last.
fn before(list: &[Task], index: usize, to: usize) -> Option<usize> {
    // Further down it goes behind the one that has the place now.
    let next = if to > index { to + 1 } else { to };
    list.get(next).map(|task| task.line)
}

fn strong(ui: &mut Ui, label: &str, size: f32) {
    let format = text::weighted(size, text::SEMIBOLD, pal().ink);
    let label = egui::text::LayoutJob::single_section(label.to_owned(), format);
    ui.label(label);
}

fn rule(ui: &mut Ui) {
    let size = vec2(ui.available_width(), 1.0);
    let (line, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(line, 0.0, pal().soft_line);
}

/// The circle of a task that nobody works on: a click ticks it off, or opens it again.
fn tick(ui: &Ui, id: Id, square: Rect, task: &Task) -> bool {
    let response = ui.interact(square, id, Sense::click());
    response.widget_info(|| {
        let role = egui::Role::CheckBox;
        egui::WidgetInfo::selected(role, true, task.done, &task.text)
    });
    let at = square.center();
    if task.done {
        super::paint_icon(ui, at, Some(MenuIcon::CircleCheck), pal().green);
    } else if response.hovered() {
        super::paint_icon(ui, at, Some(MenuIcon::CircleCheck), pal().muted);
    } else {
        state::circle(ui, at, pal().muted);
    }
    crate::button::focus_ring_in(ui, &response, square, radius::SMALL);
    response.clicked()
}

/// The dots that move a task. Gives its line while it is dragged, and whether it was let go.
fn handle(ui: &Ui, id: Id, rect: Rect, task: &Task) -> Option<(usize, bool)> {
    let place = Rect::from_center_size(
        pos2(rect.left() + 14.0, rect.center().y),
        vec2(20.0, control::ROW),
    );
    // The menu moves a task too, so that Tab does not stop here.
    let response = ui.interact(place, id, Sense::DRAG);
    let ink = if response.hovered() || response.dragged() {
        pal().ink
    } else {
        pal().muted
    };
    for x in [-2.5, 2.5] {
        for y in [-4.5, 0.0, 4.5] {
            let at = place.center() + vec2(x, y);
            ui.painter().circle_filled(at, 1.2, ink);
        }
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    let ended = response.drag_stopped();
    (response.dragged() || ended).then_some((task.line, ended))
}

/// Before which row a dragged task would go, by its place; the one after the last is below all.
/// Draws a line there until it is let go.
fn drop_at(ui: &Ui, places: &[(usize, Rect)], ended: bool) -> Option<usize> {
    let pointer = ui.input(|input| input.pointer.latest_pos())?;
    let (_, last) = places.last()?;
    let to = places
        .iter()
        .position(|(_, rect)| pointer.y < rect.center().y);
    if !ended {
        let y = to.map_or(last.bottom(), |to| places[to].1.top());
        let line = Stroke::new(2.0_f32, pal().accent);
        ui.painter().hline(last.x_range(), y, line);
    }
    Some(to.unwrap_or(places.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_task_takes_the_place_it_was_given() {
        let text = "- [ ] A\n- [ ] B\n- [ ] C\n";
        let list = specs::tasks(text);
        let moved = |index: usize, to| {
            let text = specs::move_task(text, list[index].line, before(&list, index, to));
            let names = specs::tasks(&text).into_iter().map(|task| task.text);
            names.collect::<String>()
        };
        assert_eq!(moved(0, 1), "BAC");
        assert_eq!(moved(0, 2), "BCA");
        assert_eq!(moved(2, 0), "CAB");
        assert_eq!(moved(2, 3), "ABC");
        assert_eq!(moved(1, 1), "ABC");
    }
}
