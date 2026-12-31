//! The rows of a result: ordered and filtered here, without another query, and the values of the
//! chosen row beside them.

use super::Table;
use super::driver::Row;
use super::tree::Field;
use crate::button::IconButton;
use crate::empty_state::EmptyState;
use crate::pal;
use crate::table::{self, Order};
use crate::theme::table::ROW;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use egui::{
    Align, Event, Id, Key, Label, Layout, Modifiers, Rect, RichText, Role, Sense, Stroke, Ui,
    UiBuilder, WidgetInfo, vec2,
};
use egui_extras::{Column, TableBuilder};
use std::cmp::Ordering;

/// The room of the values at the side, and the least that the rows keep beside them.
const DETAILS: f32 = 250.0;
const LEAST_ROWS: f32 = 360.0;
/// The column with the number of a row.
const NUMBER: f32 = 44.0;
/// How many rows say how wide a column is at first.
const SAMPLE: usize = 30;

/// The column that orders the rows, and how.
type Ordered = Option<(usize, Order)>;

/// How a result is looked at.
#[derive(Default)]
pub(super) struct View {
    order: Ordered,
    pub(super) filter: String,
    /// The rows that are shown, in their order.
    shown: Vec<usize>,
    /// What `shown` was made from: the number of rows, the order and the filter.
    made: Option<(usize, Ordered, String)>,
    /// The chosen cell: a place in `shown`, and a column.
    chosen: Option<(usize, usize)>,
    scroll: bool,
}

impl View {
    pub(super) fn shown(&self) -> usize {
        self.shown.len()
    }

    /// Orders and filters the rows again when something changed.
    fn update(&mut self, table: &Table) {
        let now = (table.rows.len(), self.order, self.filter.clone());
        if self.made.as_ref() == Some(&now) {
            return;
        }
        let row = self.chosen.and_then(|(at, _)| self.shown.get(at).copied());
        let query = self.filter.trim().to_lowercase();
        self.shown = (0..table.rows.len())
            .filter(|at| query.is_empty() || contains(&table.rows[*at], &query))
            .collect();
        if let Some((column, order)) = self.order {
            let numbers = numeric(table, column);
            let value = |at: &usize| table.rows[*at].get(column).and_then(Option::as_deref);
            self.shown
                .sort_by(|one, other| compare(value(one), value(other), numbers, order));
        }
        // The same row stays chosen where it is now.
        self.chosen = self.chosen.and_then(|(_, column)| {
            let at = self.shown.iter().position(|at| Some(*at) == row)?;
            Some((at, column))
        });
        self.made = Some(now);
    }

    fn press_title(&mut self, column: usize, numbers: bool) {
        let first = if numbers { Order::Down } else { Order::Up };
        self.order = Some(match self.order {
            Some((at, Order::Up)) if at == column => (column, Order::Down),
            Some((at, Order::Down)) if at == column => (column, Order::Up),
            _ => (column, first),
        });
    }

    /// Moves the chosen cell by rows and columns.
    fn go(&mut self, (rows, columns): (isize, isize), width: usize) {
        if self.shown.is_empty() || width == 0 {
            return;
        }
        let (row, column) = self.chosen.unwrap_or_default();
        let (row, column) = if self.chosen.is_some() {
            let row = row.saturating_add_signed(rows).min(self.shown.len() - 1);
            (row, column.saturating_add_signed(columns).min(width - 1))
        } else {
            (row, column)
        };
        self.chosen = Some((row, column));
        self.scroll = true;
    }
}

fn contains(row: &Row, query: &str) -> bool {
    row.iter()
        .flatten()
        .any(|value| value.to_lowercase().contains(query))
}

fn numeric(table: &Table, column: usize) -> bool {
    table::numeric(table.rows.iter().map(|row| row.get(column)?.as_deref()))
}

/// Empty values are always at the end.
fn compare(one: Option<&str>, other: Option<&str>, numbers: bool, order: Order) -> Ordering {
    let (one, other) = match (one, other) {
        (Some(one), Some(other)) => (one, other),
        (one, other) => return one.is_none().cmp(&other.is_none()),
    };
    let number = |text: &str| text.parse::<f64>().ok().filter(|_| numbers);
    let ordering = match (number(one), number(other)) {
        // Long numbers can be the same as `f64`.
        (Some(first), Some(second)) => first.total_cmp(&second).then_with(|| one.cmp(other)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => one.to_lowercase().cmp(&other.to_lowercase()),
    };
    match order {
        Order::Up => ordering,
        Order::Down => ordering.reverse(),
    }
}

/// The row as an object of JSON, with its columns in their order.
fn as_json(table: &Table, row: &Row) -> String {
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    let lines = table.columns.iter().zip(row).enumerate();
    let lines = lines.map(|(at, (column, value))| {
        let value = match value {
            None => "null".to_owned(),
            Some(value) => {
                let number =
                    numeric(table, at) && serde_json::from_str::<serde_json::Number>(value).is_ok();
                if number { value.clone() } else { quoted(value) }
            }
        };
        format!("  {}: {value}", quoted(column))
    });
    format!("{{\n{}\n}}", lines.collect::<Vec<_>>().join(",\n"))
}

/// The type of a column, when the result is a table whose columns are known.
fn kind<'a>(fields: Option<&'a [Field]>, column: &str) -> &'a str {
    fields
        .into_iter()
        .flatten()
        .find(|field| field.name == column)
        .map_or("", |field| &field.kind)
}

/// Draws the rows, and the values of the chosen one where there is room for them.
pub(super) fn show(ui: &mut Ui, table: &Table, fields: Option<&[Field]>, view: &mut View) {
    view.update(table);
    let whole = ui.available_rect_before_wrap();
    let beside = view.chosen.is_some() && whole.width() >= LEAST_ROWS + DETAILS;
    let (rows, details) = if beside {
        whole.split_left_right_at_x(whole.right() - DETAILS)
    } else {
        (whole, Rect::NOTHING)
    };
    let id = ui.unique_id().with("result-rows");
    keys(ui, rows, id, table, view);
    let builder = UiBuilder::new().max_rect(rows).id_salt("result-rows");
    let mut inner = ui.new_child(builder);
    inner.set_clip_rect(rows.intersect(ui.clip_rect()));
    if view.shown.is_empty() && !table.rows.is_empty() {
        EmptyState::new(MenuIcon::Search, t!("database.result.no_match"))
            .about(t!("database.result.no_match.about"))
            .show(&mut inner);
    } else if grid(&mut inner, table, fields, view) {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    if beside {
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().vline(details.left(), details.y_range(), line);
        let builder = UiBuilder::new()
            .max_rect(details.shrink2(vec2(12.0, 4.0)))
            .id_salt("result-values");
        values(&mut ui.new_child(builder), table, view);
    }
    ui.allocate_rect(whole, Sense::hover());
}

/// The rows are one stop of Tab. The arrows go from cell to cell in them.
fn keys(ui: &Ui, rect: Rect, id: Id, table: &Table, view: &mut View) {
    let focus = ui.interact(rect, id, Sense::FOCUSABLE);
    focus.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Group, true, t!("database.result.rows"));
        let cell = view.chosen.and_then(|(row, column)| {
            let value = table.rows.get(*view.shown.get(row)?)?.get(column)?;
            let value = value.as_deref().unwrap_or("NULL");
            Some(format!("{}: {value}", table.columns.get(column)?))
        });
        info.current_text_value = cell;
        info
    });
    if !focus.has_focus() {
        return;
    }
    let arrows = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..egui::EventFilter::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, arrows));
    let page = crate::chrome::whole(rect.height() / (ROW + 4.0)).saturating_sub(2);
    let page = page.max(1).cast_signed();
    let far = view.shown.len().cast_signed();
    let moves = [
        (Key::ArrowUp, (-1, 0)),
        (Key::ArrowDown, (1, 0)),
        (Key::ArrowLeft, (0, -1)),
        (Key::ArrowRight, (0, 1)),
        (Key::PageUp, (-page, 0)),
        (Key::PageDown, (page, 0)),
        (Key::Home, (-far, 0)),
        (Key::End, (far, 0)),
    ];
    for (key, by) in moves {
        if ui.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
            view.go(by, table.columns.len());
        }
    }
    let copies = ui.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| !matches!(event, Event::Copy));
        input.events.len() < before
    });
    if copies
        && let Some((row, column)) = view.chosen
        && let Some(value) = view
            .shown
            .get(row)
            .and_then(|row| table.rows[*row].get(column))
    {
        ui.copy_text(value.clone().unwrap_or_default());
    }
}

/// How wide a column is at first: as wide as its title and its first values.
fn width(table: &Table, column: usize, kind: &str) -> f32 {
    let title = table.columns[column].chars().count() as f32 * 7.2;
    // The note is smaller, and there is room for the arrow of the order.
    let title = title + kind.chars().count() as f32 * 6.2 + 24.0;
    let values = table.rows.iter().take(SAMPLE);
    let values = values.filter_map(|row| row.get(column)?.as_ref());
    let longest = values.map(|value| value.chars().take(60).count()).max();
    let longest = longest.unwrap_or_default() as f32 * 7.8;
    (longest.max(title) + 16.0).clamp(72.0, 300.0)
}

/// The rows in view, which are the only ones laid out. True when a cell was pressed.
#[expect(
    clippy::disallowed_methods,
    reason = "one of the few places that lay out a table"
)]
fn grid(ui: &mut Ui, table: &Table, fields: Option<&[Field]>, view: &mut View) -> bool {
    let columns: Vec<(&str, &str, bool)> = table
        .columns
        .iter()
        .enumerate()
        .map(|(at, name)| (name.as_str(), kind(fields, name), numeric(table, at)))
        .collect();
    let mut pressed = None;
    let mut title = None;
    egui::ScrollArea::horizontal()
        .id_salt("sql-result-columns")
        .show(ui, |ui| {
            let mut builder = TableBuilder::new(ui)
                // Each set of columns has widths of its own, also once their types are known.
                .id_salt(("sql-result", &table.columns, fields.is_some()))
                .resizable(true)
                .sense(Sense::CLICK)
                .auto_shrink([false, false])
                // The dock can be lower than the default minimum of 200 points.
                .min_scrolled_height(0.0)
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::exact(NUMBER));
            for (at, (_, kind, _)) in columns.iter().enumerate() {
                let width = width(table, at, kind);
                builder = builder.column(Column::initial(width).at_least(40.0).clip(true));
            }
            if std::mem::take(&mut view.scroll)
                && let Some((row, _)) = view.chosen
            {
                builder = builder.scroll_to_row(row, None);
            }
            builder
                .header(ROW, |mut header| {
                    header.col(|ui| table::title(ui, "#", true));
                    for (at, (name, kind, numbers)) in columns.iter().enumerate() {
                        let order = view.order.filter(|(column, _)| *column == at);
                        let order = order.map(|(_, order)| order);
                        header.col(|ui| {
                            let title_cell =
                                table::sortable_with(ui, (name, kind), *numbers, order);
                            if title_cell.clicked() {
                                title = Some((at, *numbers));
                            }
                        });
                    }
                })
                .body(|body| {
                    body.rows(ROW, view.shown.len(), |mut row| {
                        let at = row.index();
                        let values = &table.rows[view.shown[at]];
                        let chosen = view.chosen.filter(|(row, _)| *row == at);
                        row.set_selected(chosen.is_some());
                        let (_, number) = row.col(|ui| {
                            table::aligned(ui, true, |ui| {
                                let number = RichText::new((at + 1).to_string());
                                let number = number.size(text::CAPTION).color(pal().muted);
                                ui.add(Label::new(number).selectable(false));
                            });
                        });
                        if number.clicked() {
                            pressed = Some((at, chosen.map_or(0, |(_, column)| column)));
                        }
                        for (column, (_, _, numbers)) in columns.iter().enumerate() {
                            let value = values.get(column).and_then(Option::as_deref);
                            let here = chosen.is_some_and(|(_, at)| at == column);
                            let (_, cell) = row.col(|ui| {
                                if here {
                                    let rect = ui.max_rect().expand2(vec2(5.0, 1.0));
                                    let line = Stroke::new(1.0_f32, pal().accent);
                                    let inside = egui::StrokeKind::Inside;
                                    ui.painter().rect_stroke(rect, 3.0, line, inside);
                                }
                                table::value_cell(ui, value, *numbers);
                            });
                            if cell.clicked() {
                                pressed = Some((at, column));
                            }
                        }
                    });
                });
        });
    if let Some((column, numbers)) = title {
        view.press_title(column, numbers);
    }
    if pressed.is_some() {
        view.chosen = pressed;
    }
    pressed.is_some()
}

/// The values of the chosen row, whole and below each other.
fn values(ui: &mut Ui, table: &Table, view: &mut View) {
    let Some((at, _)) = view.chosen else {
        return;
    };
    let Some(row) = view.shown.get(at).map(|row| &table.rows[*row]) else {
        return;
    };
    let mut step = 0;
    let bar = vec2(ui.available_width(), 32.0);
    ui.allocate_ui_with_layout(bar, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let button = |icon, name| IconButton::new(icon, name);
        let last = at + 1 == view.shown.len();
        let next = button(MenuIcon::ChevronDown, t!("database.result.next_row"));
        if ui.add(next.enabled(!last)).clicked() {
            step = 1;
        }
        let previous = button(MenuIcon::ChevronUp, t!("database.result.previous_row"));
        if ui.add(previous.enabled(at > 0)).clicked() {
            step = -1;
        }
        let copy = button(MenuIcon::Copy, t!("database.result.copy_row"));
        if ui.add(copy).clicked() {
            ui.copy_text(as_json(table, row));
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let title = t!("database.result.row", number = at + 1);
            let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
            let title = egui::text::LayoutJob::single_section(title.into_owned(), format);
            ui.add(Label::new(title).truncate());
        });
    });
    egui::ScrollArea::vertical()
        .id_salt("result-row")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (column, value) in table.columns.iter().zip(row) {
                let name = RichText::new(column).size(text::CAPTION);
                ui.label(name.color(pal().muted));
                let value = table::value(value.as_deref());
                ui.add(Label::new(value).wrap().selectable(true));
                ui.add_space(8.0);
            }
        });
    if step != 0 {
        view.go((step, 0), table.columns.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(row: &[Option<&str>]) -> Row {
        row.iter().map(|value| value.map(str::to_owned)).collect()
    }

    fn table(values: &[&[Option<&str>]]) -> Table {
        Table {
            columns: vec!["id".into(), "name".into()],
            rows: values.iter().map(|row| owned(row)).collect(),
        }
    }

    #[test]
    fn numbers_are_ordered_as_numbers_and_nulls_are_last() {
        let table = table(&[
            &[Some("9"), Some("b")],
            &[None, Some("A")],
            &[Some("10"), None],
        ]);
        let mut view = View::default();
        view.press_title(0, true);
        view.update(&table);
        assert_eq!(view.shown, [2, 0, 1]);
        view.press_title(0, true);
        view.update(&table);
        assert_eq!(view.shown, [0, 2, 1]);
        view.press_title(1, false);
        view.update(&table);
        assert_eq!(view.shown, [1, 0, 2]);
    }

    #[test]
    fn a_chosen_row_stays_chosen_in_another_order() {
        let table = table(&[
            &[Some("1"), Some("one")],
            &[Some("2"), Some("two")],
            &[Some("3"), Some("three")],
        ]);
        let mut view = View::default();
        view.update(&table);
        view.go((0, 0), 2);
        view.go((2, 1), 2);
        assert_eq!(view.chosen, Some((2, 1)));
        view.press_title(0, true);
        view.update(&table);
        assert_eq!(view.chosen, Some((0, 1)));
        view.filter = "TW".into();
        view.update(&table);
        assert_eq!((view.shown.as_slice(), view.chosen), (&[1][..], None));
    }

    #[test]
    fn a_row_is_copied_with_its_types() {
        let table = table(&[&[Some("12.50"), Some("a \"b\"")], &[Some("7"), None]]);
        assert_eq!(
            as_json(&table, &table.rows[0]),
            "{\n  \"id\": 12.50,\n  \"name\": \"a \\\"b\\\"\"\n}"
        );
        assert!(as_json(&table, &table.rows[1]).contains("\"name\": null"));
    }
}
