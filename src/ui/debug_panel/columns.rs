//! The parts of the panel: the frames of the call stack, the tree of the variables, the output
//! and the breakpoints.

use super::Click;
use crate::badge::Badge;
use crate::chrome::text_cell;
use crate::debugger::{Session, StackFrame, ValueEdit, Variable};
use crate::i18n::plural;
use crate::list_row::ListRow;
use crate::menu::{self, Item};
use crate::section::chevron;
use crate::text_field::TextField;
use crate::theme::{control, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use crate::{Ui, name, pal};
use egui::{
    Align, Color32, FontId, Frame, Key, Label, Layout, Margin, Modifiers, Rect, Response, RichText,
    Sense, Stroke, UiBuilder, pos2, vec2,
};
use std::borrow::Cow;

/// The line above a part.
const TITLE: f32 = 28.0;
/// How far each level of the variables goes in.
const STEP: f32 = 16.0;
/// Beside the rows.
const AROUND: i8 = 6;

/// The name of a part, how many things it has, and what it is about at the right.
pub(super) fn title(ui: &mut Ui, name: &str, count: Option<usize>, note: &str) {
    let size = vec2(ui.available_width(), TITLE);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let middle = rect.center().y;
    let format = text::weighted(text::SMALL, text::SEMIBOLD, pal().muted);
    let name = parts::text(ui, name, format, rect.width() - 20.0);
    let left = rect.left() + 12.0;
    parts::paint_text(ui, &name, left, middle);
    let mut after = left + name.size().x + 8.0;
    if let Some(count) = count {
        let count = Badge::count(count.to_string(), false).lay_out(ui.painter());
        after = count.paint(ui.painter(), after, middle).right() + 8.0;
    }
    let room = rect.right() - 12.0 - after;
    if !note.is_empty() && room > 24.0 {
        let format = text::weighted(text::SMALL, text::NORMAL, pal().muted);
        let note = parts::text(ui, note, format, room);
        parts::paint_text(ui, &note, rect.right() - 12.0 - note.size().x, middle);
    }
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
}

/// The file and the line of a frame, when they are known.
pub(super) fn place_of(frame: &StackFrame) -> Option<String> {
    let path = frame.path.as_ref()?;
    Some(format!("{}:{}", name(path), frame.line))
}

pub(super) fn around(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let margin = Margin::symmetric(AROUND, 4);
    Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        contents(ui);
    });
}

/// The frames. Those from outside of the project are one row until they are wanted.
pub(super) fn stack(ui: &mut Ui, session: &Session, outside: bool) -> Option<Click> {
    let mut click = None;
    let others = session.frames.iter().filter(|frame| !session.is_own(frame));
    let others = others.count();
    // There would be nothing else, or the chosen one would be hidden.
    let chosen = session.frames.get(session.frame);
    let forced = others == session.frames.len() || chosen.is_some_and(|it| !session.is_own(it));
    around(ui, |ui| {
        for (index, frame) in session.frames.iter().enumerate() {
            let own = session.is_own(frame);
            if !(own || outside || forced) {
                continue;
            }
            if frame_row(ui, frame, (index == session.frame, own)).clicked() {
                click = Some(Click::Frame(index));
            }
        }
        if others == 0 || forced {
            return;
        }
        let label = plural("debug_panel.outside", others);
        let look = ListRow::new().expanded(outside).quiet(true);
        let (rect, response) = look.show(ui, &label);
        let arrow = pos2(rect.left() + 12.0, rect.center().y);
        ui.painter().add(chevron(arrow, outside, pal().muted));
        let font = FontId::proportional(text::SMALL);
        let room = (rect.left() + 26.0, rect.width() - 34.0);
        text_cell(ui, rect, room, (&label, font, look.ink()));
        if response.clicked() {
            click = Some(Click::Outside);
        }
    });
    click
}

fn frame_row(ui: &mut Ui, frame: &StackFrame, (chosen, own): (bool, bool)) -> Response {
    let look = ListRow::new().selected(chosen).quiet(!own);
    let place = place_of(frame);
    let said = place.as_ref();
    let said = said.map_or_else(
        || frame.name.clone(),
        |place| format!("{}, {place}", frame.name),
    );
    let (rect, response) = look.show(ui, &said);
    let mut right = rect.right() - 10.0;
    if let Some(place) = &place {
        let font = FontId::proportional(text::SMALL);
        let ink = if chosen { look.ink() } else { pal().muted };
        let place = ui.painter().layout_no_wrap(place.clone(), font, ink);
        // The function is more important.
        if place.size().x < rect.width() * 0.6 {
            right -= place.size().x;
            let at = pos2(right, rect.center().y - place.size().y / 2.0);
            ui.painter().galley(at, place, ink);
            right -= 8.0;
        }
    }
    let left = rect.left() + 10.0;
    let font = FontId::monospace(text::SMALL);
    let name = (frame.name.as_str(), font, look.ink());
    if text_cell(ui, rect, (left, (right - left).max(0.0)), name) {
        return response.on_hover_text(said);
    }
    response
}

/// The variables of the chosen frame: the name, the value and the type each have a column.
pub(super) fn variables(ui: &mut Ui, session: &Session) -> Option<Click> {
    let mut click = None;
    around(ui, |ui| {
        let names = (ui.available_width() * 0.3).clamp(110.0, 240.0);
        let edit = session.edit.as_ref();
        for (index, variable) in session.variables.iter().enumerate() {
            let pressed = ui.push_id(&variable.place, |ui| {
                if variable.is_scope() {
                    let children = session.variables[index + 1..].iter();
                    let children = children.take_while(|row| !row.is_scope());
                    let count = children.filter(|row| row.depth == 1).count();
                    scope_row(ui, variable, count)
                } else if let Some(edit) = edit.filter(|edit| edit.place == variable.place) {
                    click = edit_row(ui, variable, names, edit);
                    false
                } else {
                    let changes = session.can_change(variable);
                    let (pressed, edits) = variable_row(ui, variable, names, changes);
                    if edits {
                        click = Some(Click::Edit(index));
                    }
                    pressed
                }
            });
            if pressed.inner {
                click = click.take().or(Some(Click::Toggle(index)));
            }
        }
    });
    click
}

/// Whether the row was pressed, also with the arrow keys as in other trees.
fn toggles(ui: &Ui, response: &Response, variable: &Variable) -> bool {
    let key = if variable.expanded {
        Key::ArrowLeft
    } else {
        Key::ArrowRight
    };
    variable.reference != 0
        && (response.clicked()
            || response.has_focus()
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, key)))
}

/// The names that adapters give in English.
fn scope_name(name: &str) -> Cow<'_, str> {
    match name {
        "Locals" => t!("debug_panel.scope.locals"),
        "Globals" => t!("debug_panel.scope.globals"),
        "Superglobals" => t!("debug_panel.scope.superglobals"),
        "User defined constants" => t!("debug_panel.scope.constants"),
        _ => name.into(),
    }
}

fn scope_row(ui: &mut Ui, scope: &Variable, count: usize) -> bool {
    let look = ListRow::new().expanded(scope.expanded);
    let title = scope_name(&scope.name);
    let (rect, response) = look.show(ui, &title);
    let middle = rect.center().y;
    let arrow = pos2(rect.left() + 12.0, middle);
    ui.painter()
        .add(chevron(arrow, scope.expanded, pal().muted));
    let format = text::weighted(text::SMALL, text::SEMIBOLD, pal().ink);
    let name = parts::text(ui, &title, format, rect.width() - 40.0);
    parts::paint_text(ui, &name, rect.left() + 26.0, middle);
    if scope.expanded && count > 0 {
        let count = parts::plain(ui, &count.to_string(), text::SMALL, pal().muted);
        parts::paint_text(ui, &count, rect.left() + 34.0 + name.size().x, middle);
    }
    toggles(ui, &response, scope)
}

/// A variable whose new value is typed.
fn edit_row(ui: &mut Ui, variable: &Variable, names: f32, edit: &ValueEdit) -> Option<Click> {
    // The field needs a little more than a row.
    let size = vec2(ui.available_width(), control::HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ListRow::new().marked(true).fill(ui, rect, false);
    let start = rect.left() + 42.0 + (variable.depth - 1) as f32 * STEP;
    let value = (rect.left() + names).max(start + 48.0);
    let code = FontId::monospace(text::SMALL);
    let name = (variable.name.as_str(), code, pal().blue);
    text_cell(ui, rect, (start, value - start - 8.0), name);
    let place = Rect::from_min_max(
        pos2(value - 8.0, rect.top()),
        pos2(rect.right() - 8.0, rect.bottom()),
    );
    let place = UiBuilder::new()
        .max_rect(place)
        .layout(Layout::left_to_right(Align::Center));
    let mut text = edit.text.clone();
    let label = t!("debug_panel.new_value", name = variable.name);
    let field = TextField::new(&mut text).name(label).code().toolbar();
    let response = ui.new_child(place).add(field.invalid(edit.error.is_some()));
    if let Some(error) = &edit.error {
        ui.horizontal(|ui| {
            ui.add_space(value - 8.0 - rect.left());
            let error = RichText::new(error).size(text::SMALL).color(pal().error);
            ui.add(Label::new(error).wrap());
        });
    }
    if edit.fresh {
        response.request_focus();
        return Some(Click::Typed(text));
    }
    if response.lost_focus() {
        let enter = ui.input(|input| input.key_pressed(Key::Enter));
        return Some(if enter { Click::Change } else { Click::Leave });
    }
    response.changed().then_some(Click::Typed(text))
}

/// Whether the row was pressed, and whether its value is to be changed.
fn variable_row(ui: &mut Ui, variable: &Variable, names: f32, changes: bool) -> (bool, bool) {
    let branch = variable.reference != 0;
    let mut look = ListRow::new();
    if branch {
        look = look.expanded(variable.expanded);
    }
    let mut said = vec![variable.name.as_str(), &variable.value];
    if !variable.kind.is_empty() {
        said.push(&variable.kind);
    }
    let changed = t!("debug_panel.changed");
    if variable.changed {
        said.push(&changed);
    }
    let (rect, response) = look.show(ui, &said.join(", "));
    let middle = rect.center().y;
    let indent = (variable.depth - 1) as f32 * STEP;
    let left = rect.left() + 28.0 + indent;
    if branch {
        let arrow = pos2(left, middle);
        ui.painter()
            .add(chevron(arrow, variable.expanded, pal().muted));
    }
    let code = FontId::monospace(text::SMALL);
    let start = left + 14.0;
    let value = (rect.left() + names).max(start + 48.0);
    let name = (variable.name.as_str(), code.clone(), pal().blue);
    let mut cut = text_cell(ui, rect, (start, value - start - 8.0), name);

    let mut right = rect.right() - 10.0;
    if !variable.kind.is_empty() && right - value > 120.0 {
        let format = text::weighted(text::SMALL, text::NORMAL, pal().muted);
        let kind = parts::text(ui, &variable.kind, format, (right - value) * 0.4);
        cut |= kind.elided;
        right -= kind.size().x;
        parts::paint_text(ui, &kind, right, middle);
        right -= 12.0;
    }
    let line = variable.value.replace('\n', " ");
    let ink = value_ink(&line);
    let room = (right - value).max(0.0);
    if variable.changed {
        let shown = crate::chrome::cut_text(ui, &line, room, code.clone(), ink);
        let size = vec2(shown.size().x + 8.0, 20.0);
        let mark = Rect::from_min_size(pos2(value - 4.0, middle - 10.0), size);
        let tint = pal().amber.gamma_multiply(0.22);
        ui.painter().rect_filled(mark, 4.0, tint);
    }
    cut |= text_cell(ui, rect, (value, room), (&line, code, ink));
    let pressed = toggles(ui, &response, variable);
    let on_value = response
        .interact_pointer_pos()
        .is_some_and(|at| at.x >= value - 4.0);
    let mut edits = changes && on_value && response.double_clicked();
    menu::context(&response).show(|ui| {
        if changes && Item::new(t!("debug_panel.change_value")).chosen(ui) {
            edits = true;
        }
        let copy = Item::new(t!("debug_panel.copy_value")).icon(MenuIcon::Copy);
        if copy.chosen(ui) {
            ui.copy_text(variable.value.clone());
        }
        if Item::new(t!("debug_panel.copy_name")).chosen(ui) {
            ui.copy_text(variable.name.clone());
        }
    });
    if cut || variable.changed {
        response.on_hover_ui(|ui| hint(ui, variable));
    }
    (pressed, edits)
}

/// The whole value, which can have several lines.
fn hint(ui: &mut Ui, variable: &Variable) {
    ui.set_max_width(480.0);
    let value: String = variable.value.chars().take(4_000).collect();
    ui.label(RichText::new(format!("{} = {value}", variable.name)).monospace());
    if !variable.kind.is_empty() {
        ui.label(RichText::new(&variable.kind).color(pal().muted));
    }
    if variable.changed {
        ui.label(t!("debug_panel.changed.about"));
    }
}

/// Numbers and the like stand apart from texts and objects.
fn value_ink(value: &str) -> Color32 {
    let word = matches!(
        value,
        "true" | "false" | "True" | "False" | "None" | "null" | "nil"
    );
    if word || value.parse::<f64>().is_ok() {
        pal().amber
    } else if value.starts_with(['"', '\'']) {
        pal().green
    } else {
        pal().ink
    }
}

/// What the program wrote.
pub(super) fn output(ui: &mut Ui, session: &Session, scrolls: bool) {
    let contents = |ui: &mut Ui| {
        let margin = Margin::symmetric(12, 8);
        Frame::new().inner_margin(margin).show(ui, |ui| {
            let text = RichText::new(&session.output);
            let text = text.monospace().size(text::SMALL).color(pal().ink);
            ui.add(Label::new(text).selectable(true).wrap());
        });
    };
    if scrolls {
        egui::ScrollArea::vertical()
            .id_salt("debug-output")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, contents);
    } else {
        contents(ui);
    }
}
