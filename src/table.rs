//! What the tables of the app have in common: the cells of the header and of the rows. Their
//! lines and colors are set in [`crate::theme::apply`].

use crate::button::focus_ring_in;
use crate::pal;
use crate::theme::{radius, table, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::ui::parts;
use egui::{
    Align, Color32, Context, FontId, Id, Label, Layout, Rect, Response, RichText, Role, Sense,
    TextFormat, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use egui_extras::TableRow;

/// How the rows are ordered by a column.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Order {
    #[default]
    Up,
    Down,
}

/// The title of a column. That of a column with numbers is at the right, as they are.
pub(crate) fn title(ui: &mut Ui, label: &str, numbers: bool) {
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().muted);
    let title = egui::text::LayoutJob::single_section(label.to_owned(), format);
    aligned(ui, numbers, |ui| ui.add(Label::new(title).truncate()));
}

/// The title of a column that the rows can be ordered by. A click orders them, and a second one
/// reverses that: this is up to the caller. `order` is the one of this column now.
pub(crate) fn sortable(ui: &mut Ui, label: &str, numbers: bool, order: Option<Order>) -> Response {
    sortable_with(ui, (label, ""), numbers, order)
}

/// The same with a muted note after the title, such as the type of the values.
pub(crate) fn sortable_with(
    ui: &mut Ui,
    (label, note): (&str, &str),
    numbers: bool,
    order: Option<Order>,
) -> Response {
    let size = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_sort_direction(match order {
            Some(Order::Up) => egui::accesskit::SortDirection::Ascending,
            Some(Order::Down) => egui::accesskit::SortDirection::Descending,
            None => egui::accesskit::SortDirection::Other,
        });
    });
    // With the room around the cell.
    let whole = rect.expand2(ui.visuals().table.cell_margin.sum() / 2.0);
    let ink = if response.hovered() || order.is_some() {
        pal().ink
    } else {
        pal().muted
    };
    if response.hovered() {
        ui.painter().rect_filled(whole, 0.0, pal().hover);
    }
    let arrow = if order.is_some() { table::ARROW } else { 0.0 };
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, ink);
    let title = parts::text(ui, label, format, rect.width() - arrow);
    let room = rect.width() - arrow - title.size().x - table::NOTE_GAP;
    let note = (!note.is_empty() && room > table::LEAST_NOTE)
        .then(|| parts::plain(ui, note, text::CAPTION, pal().muted))
        .filter(|note| note.size().x <= room);
    let beside = note
        .as_ref()
        .map_or(0.0, |note| table::NOTE_GAP + note.size().x);
    let left = if numbers {
        rect.right() - title.size().x - beside
    } else {
        rect.left()
    };
    parts::paint_text(ui, &title, left, rect.center().y);
    if let Some(note) = &note {
        let left = left + title.size().x + table::NOTE_GAP;
        parts::paint_text(ui, note, left, rect.center().y);
    }
    if let Some(order) = order {
        let icon = match order {
            Order::Up => MenuIcon::ArrowUp,
            Order::Down => MenuIcon::ArrowDown,
        };
        let half = table::ARROW / 2.0;
        let x = if numbers {
            left - half
        } else {
            left + title.size().x + beside + half
        };
        let square = Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(12.0));
        menu_icons::paint(ui, square, icon, pal().accent);
    }
    focus_ring_in(ui, &response, whole, 0);
    if title.elided {
        response.on_hover_text(label)
    } else {
        response
    }
}

/// A number, at the right and in the font of code, so that the digits line up.
pub(crate) fn number(ui: &mut Ui, value: impl Into<String>) -> Response {
    let value = RichText::new(value).monospace().size(text::SMALL);
    aligned(ui, true, |ui| ui.add(Label::new(value).truncate()))
}

/// A state: a dot and a word, not only a color.
pub(crate) fn state(ui: &mut Ui, color: Color32, word: &str) {
    ui.spacing_mut().item_spacing.x = table::DOT_GAP;
    let (dot, _) = ui.allocate_exact_size(Vec2::splat(table::DOT), Sense::hover());
    ui.painter()
        .circle_filled(dot.center(), table::DOT / 2.0, color);
    ui.add(Label::new(RichText::new(word).size(text::SMALL)).truncate());
}

/// The first cell of a row that can be chosen, see [`pick`]. The table draws its surface.
pub(crate) fn name(
    row: &mut TableRow<'_, '_>,
    name: &str,
    selected: bool,
    enabled: bool,
) -> Response {
    let mut title = None;
    let (_, cell) = row.col(|ui| {
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), sense);
        response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, name));
        let ink = match (enabled, selected) {
            (false, _) => pal().muted,
            (true, true) => pal().active_ink,
            (true, false) => pal().ink,
        };
        let format = TextFormat::simple(FontId::proportional(text::SMALL), ink);
        let label = parts::text(ui, name, format, rect.width());
        parts::paint_text(ui, &label, rect.left(), rect.center().y);
        focus_ring_in(
            ui,
            &response,
            rect.expand2(vec2(6.0, 1.0)),
            radius::CHECKBOX,
        );
        title = Some(response.on_hover_text(name));
    });
    title.unwrap_or(cell)
}

/// Whether these values of a column are all numbers. Empty ones do not count.
pub(crate) fn numeric<'a>(values: impl Iterator<Item = Option<&'a str>>) -> bool {
    let mut values = values.flatten().take(SAMPLE).peekable();
    values.peek().is_some() && values.all(|value| value.parse::<f64>().is_ok_and(f64::is_finite))
}

/// How many values decide what a column has.
const SAMPLE: usize = 50;

/// A value of a database: `NULL` stands apart from an empty string.
pub(crate) fn value(value: Option<&str>) -> RichText {
    match value {
        Some(value) => RichText::new(value).monospace(),
        None => RichText::new("NULL")
            .monospace()
            .italics()
            .color(pal().muted),
    }
}

/// A cell with only such a value.
pub(crate) fn value_cell(ui: &mut Ui, content: Option<&str>, numbers: bool) {
    aligned(ui, numbers, |ui| {
        ui.add(Label::new(value(content)).truncate().selectable(false));
    });
}

/// Lets a row be chosen with a click anywhere in it: true when that happened. `add` draws the
/// cells and gives back the [`name`]. The table needs `Sense::CLICK`, which leaves the cells out
/// of the order of the Tab key.
pub(crate) fn pick(
    ctx: &Context,
    id: Id,
    selected: bool,
    row: &mut TableRow<'_, '_>,
    add: impl FnOnce(&mut TableRow<'_, '_>) -> Response,
) -> bool {
    // The name is above its cell, so the table does not see the pointer there.
    let id = id.with(("row", row.index()));
    if ctx.data_mut(|data| data.remove_temp::<bool>(id)).is_some() {
        row.set_hovered(true);
    }
    row.set_selected(selected);
    let name = add(row);
    if name.hovered() {
        ctx.data_mut(|data| data.insert_temp(id, true));
    }
    name.clicked() || row.response().clicked()
}

/// Lays out a cell, at the right for numbers.
pub(crate) fn aligned<R>(ui: &mut Ui, right: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    if right {
        ui.with_layout(Layout::right_to_left(Align::Center), add)
            .inner
    } else {
        add(ui)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    #[test]
    fn a_title_is_pressed_as_a_whole_and_says_the_order() {
        let page = |ui: &mut Ui, order: &mut Option<Order>| {
            crate::theme::apply(ui.ctx(), "material");
            ui.allocate_ui(vec2(120.0, 24.0), |ui| {
                if sortable(ui, "Documents", true, *order).clicked() {
                    *order = match order {
                        Some(Order::Down) => Some(Order::Up),
                        _ => Some(Order::Down),
                    };
                }
            });
        };
        let mut harness = Harness::new_ui_state(page, None);
        for order in [Order::Down, Order::Up] {
            harness.get_by_label("Documents").click();
            harness.run_steps(3);
            assert_eq!(*harness.state(), Some(order));
        }
        let title = harness.get_by_label("Documents");
        assert!((title.rect().width() - 120.0).abs() < 1.0);
        let said = title.accesskit_node().data().sort_direction();
        assert_eq!(said, Some(egui::accesskit::SortDirection::Ascending));
    }

    #[test]
    fn a_column_with_only_numbers_is_known() {
        let numbers = |values: &[Option<&str>]| numeric(values.iter().copied());
        assert!(numbers(&[Some("12"), None, Some("-1.5")]));
        assert!(!numbers(&[Some("12"), Some("a")]));
        assert!(!numbers(&[None]));
        assert!(!numbers(&[Some("NaN")]));
    }
}
