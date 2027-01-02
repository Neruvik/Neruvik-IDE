//! The breakpoints, and the exceptions that stop a program.

use super::Click;
use super::columns::around;
use crate::badge::Badge;
use crate::button::IconButton;
use crate::checkbox::{Checkbox, box_at};
use crate::debugger::{Breakpoint, Exceptions, Look, NewWatch, Question};
use crate::list_row::ListRow;
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use crate::{Ui, name, pal};
use egui::text::LayoutJob;
use egui::{
    Align, Key, Label, Layout, Pos2, Rect, RichText, Role, Sense, Shape, Stroke, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use neruvik_plugin_api::debuggers::Debugger;
use std::borrow::Cow;
use std::path::PathBuf;

/// A breakpoint and the code of its line.
pub(super) struct Point {
    pub(super) path: PathBuf,
    pub(super) line: usize,
    pub(super) code: String,
    pub(super) breakpoint: Breakpoint,
}

/// What the list has.
#[derive(Default)]
pub(super) struct Points {
    pub(super) rows: Vec<Point>,
    /// None when the program cannot stop at them.
    pub(super) exceptions: Option<Exceptions>,
    /// What the plugin says about the debugger.
    pub(super) about: Debugger,
    pub(super) new_class: Option<String>,
    pub(super) new_watch: Option<NewWatch>,
    pub(super) question: Question,
    /// They are in front of the call stack.
    pub(super) listed: bool,
}

/// The names of the parts that are in one place. The one that was pressed.
pub(super) fn titles(
    ui: &mut Ui,
    titles: &[(Cow<'_, str>, usize)],
    chosen: usize,
) -> Option<usize> {
    let size = vec2(ui.available_width(), 28.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
    let mut left = rect.left() + 12.0;
    let mut pressed = None;
    for (index, (title, count)) in titles.iter().enumerate() {
        let current = index == chosen;
        let ink = if current { pal().ink } else { pal().muted };
        let format = text::weighted(text::SMALL, text::SEMIBOLD, ink);
        let room = (rect.right() - left - 30.0).max(0.0);
        let word = parts::text(ui, title, format, room);
        let width = word.size().x;
        parts::paint_text(ui, &word, left, rect.center().y);
        let count = Badge::count(count.to_string(), false).lay_out(ui.painter());
        let middle = rect.center().y;
        let end = count
            .paint(ui.painter(), left + width + 6.0, middle)
            .right();
        let area = Rect::from_x_y_ranges((left - 4.0)..=(end + 4.0), rect.y_range());
        let response = ui.interact(area, ui.scope_id().with(("title", index)), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, current, &**title));
        crate::button::focus_ring_in(ui, &response, area.shrink(2.0), 4);
        if current {
            let line = Stroke::new(2.0_f32, pal().accent);
            ui.painter()
                .hline(left..=(left + width), rect.bottom() - 1.0, line);
        }
        if response.clicked() {
            pressed = Some(index);
        }
        left = end + 14.0;
    }
    pressed
}

/// The breakpoints with the code of their lines, and the exceptions below.
pub(super) fn rows(ui: &mut Ui, list: &Points) -> Option<Click> {
    let mut click = None;
    around(ui, |ui| {
        for point in &list.rows {
            click = point_row(ui, point).or(click.take());
        }
    });
    let Some(exceptions) = &list.exceptions else {
        return click;
    };
    if !list.rows.is_empty() {
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, pal().soft_line);
    }
    around(ui, |ui| {
        click = exception_rows(ui, list, exceptions).or(click.take());
    });
    click
}

fn point_row(ui: &mut Ui, point: &Point) -> Option<Click> {
    let mut click = None;
    let place = format!("{}:{}", name(&point.path), point.line + 1);
    let summary = crate::debugger::summary(&point.breakpoint);
    let below = if summary.is_empty() {
        &point.code
    } else {
        &summary
    };
    let mut said = vec![place.clone()];
    said.extend((!below.is_empty()).then(|| below.clone()));
    let off = point.breakpoint.off;
    said.extend(off.then(|| t!("debug_panel.off").into_owned()));
    let look = ListRow::new().height(row::TALL).quiet(off);
    let (rect, response) = look.show(ui, &said.join(", "));
    let id = response.id;
    let (path, line) = (point.path.clone(), point.line);

    let center = pos2(rect.left() + 16.0, rect.center().y);
    let area = Rect::from_center_size(center, vec2(28.0, rect.height()));
    let label = t!("debug_panel.switch", place = place);
    if box_at(ui, (id.with("on"), area), center, (!off, true), &label).clicked() {
        click = Some(Click::Switch(path.clone(), line));
    }
    let center = pos2(rect.left() + 38.0, rect.top() + 15.0);
    paint_look(ui, center, point.breakpoint.look());

    let ids = [id.with("clear"), id.with("settings")];
    let near = ui.rect_contains_pointer(rect)
        || response.has_focus()
        || ui.memory(|memory| ids.iter().any(|id| memory.has_focus(*id)));
    let mut end = rect.right() - 8.0;
    if near {
        let size = vec2(control::ROW, control::ROW);
        let mut next = || {
            let center = pos2(end - size.x / 2.0, rect.center().y);
            end -= size.x + 2.0;
            Rect::from_center_size(center, size)
        };
        let clear = IconButton::close(t!("debug_panel.clear", place = place)).row();
        if clear.show_at(ui, ids[0], next()).clicked() {
            click = Some(Click::Clear(path.clone(), line));
        }
        let more = t!("debug_panel.settings", place = place);
        let more = IconButton::new(MenuIcon::Dots, more).row();
        let button = next();
        if more.show_at(ui, ids[1], button).clicked() {
            click = Some(Click::Settings(path.clone(), line, button.left_bottom()));
        }
    }
    let left = rect.left() + 52.0;
    let place_of = |y: f32| {
        let at = pos2(left, rect.top() + y);
        let size = vec2((end - left).max(0.0), 16.0);
        UiBuilder::new()
            .max_rect(Rect::from_min_size(at, size))
            .layout(Layout::left_to_right(Align::Center))
    };
    let ink = if off { pal().muted } else { pal().ink };
    let title = RichText::new(&place).size(text::SMALL).color(ink);
    let title = Label::new(title).truncate().selectable(false);
    ui.new_child(place_of(7.0)).add(title);
    let below = RichText::new(below).size(text::CAPTION).color(pal().muted);
    let below = if summary.is_empty() {
        below.monospace()
    } else {
        below
    };
    let below = Label::new(below).truncate().selectable(false);
    ui.new_child(place_of(23.0)).add(below);
    if response.secondary_clicked() {
        let at = response
            .interact_pointer_pos()
            .unwrap_or(rect.left_bottom());
        click = Some(Click::Settings(path.clone(), line, at));
    }
    if response.clicked() && click.is_none() {
        click = Some(Click::Open(path, line));
    }
    response.on_hover_text(point.path.display().to_string());
    click
}

/// The same marks as beside the code.
fn paint_look(ui: &Ui, center: Pos2, look: Look) {
    let painter = ui.painter();
    match look {
        Look::Plain => {
            painter.circle_filled(center, 4.5, pal().error);
        }
        Look::Conditional => {
            painter.circle_filled(center, 5.5, pal().error);
            for y in [center.y - 1.6, center.y + 1.6] {
                let line = Stroke::new(1.4_f32, pal().side);
                painter.hline((center.x - 2.6)..=(center.x + 2.6), y, line);
            }
        }
        Look::Prints => {
            let corners = [(0.0, -5.5), (5.5, 0.0), (0.0, 5.5), (-5.5, 0.0)];
            let corners = corners.map(|(x, y)| center + vec2(x, y)).to_vec();
            painter.add(Shape::convex_polygon(corners, pal().amber, Stroke::NONE));
        }
        Look::Off => {
            painter.circle_stroke(center, 4.0, Stroke::new(1.4_f32, pal().muted));
        }
    }
}

fn exception_rows(ui: &mut Ui, list: &Points, exceptions: &Exceptions) -> Option<Click> {
    let mut click = None;
    let size = vec2(ui.available_width(), 28.0);
    let layout = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.add_space(8.0);
        let format = text::weighted(text::SMALL, text::SEMIBOLD, pal().muted);
        let title = t!("debug_panel.exceptions").into_owned();
        ui.label(LayoutJob::single_section(title, format));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let add = IconButton::new(MenuIcon::Plus, t!("debug_panel.exceptions.add")).row();
            if ui.add(add).clicked() {
                click = Some(Click::NewClass(Some(String::new())));
            }
        });
    });
    let mut changed = exceptions.clone();
    let all = t!("debug_panel.exceptions.all");
    line(ui, |ui| ui.add(Checkbox::new(&mut changed.all, all)));
    let uncaught = t!("debug_panel.exceptions.uncaught");
    line(ui, |ui| {
        ui.add(Checkbox::new(&mut changed.uncaught, uncaught))
    });
    let about = list.about.exceptions.clone().unwrap_or_default();
    if !about.errors.is_empty() {
        line(ui, |ui| {
            ui.add(Checkbox::new(&mut changed.errors, &about.errors))
        });
    }
    let mut gone = None;
    for (class, on) in &mut changed.classes {
        line(ui, |ui| {
            ui.add(Checkbox::new(on, class));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let remove = t!("debug_panel.exceptions.remove", class = class);
                if ui.add(IconButton::close(remove).row()).clicked() {
                    gone = Some(class.clone());
                }
            });
        });
    }
    if let Some(class) = gone {
        changed.classes.remove(&class);
    }
    if changed != *exceptions {
        click = Some(Click::Exceptions(changed));
    }
    if let Some(class) = &list.new_class {
        let mut class = class.clone();
        line(ui, |ui| {
            let field = TextField::new(&mut class).toolbar().code();
            let field = field.name(t!("debug_panel.exceptions.class"));
            let id = ui.scope_id().with("new-class");
            let fresh = ui.ctx().read_response(id).is_none();
            let response = ui.add(field.hint(&about.example).id(id));
            if fresh {
                response.request_focus();
            }
            if response.lost_focus() {
                let enter = ui.input(|input| input.key_pressed(Key::Enter));
                let class = class.trim();
                click = Some(if enter && !class.is_empty() {
                    Click::AddClass(class.to_owned())
                } else {
                    Click::NewClass(None)
                });
            } else if response.changed() {
                click = Some(Click::NewClass(Some(class.clone())));
            }
        });
    }
    click
}

/// A row with a checkbox, below those of the breakpoints.
fn line<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) {
    let size = vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(8.0);
        contents(ui);
    });
}
