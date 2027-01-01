//! The rows of a result: ordered and filtered here, without another query, and the values of the
//! chosen row beside them. A [`Page`] of a table has its order from the server, and can change its
//! cells in their place.

use super::Table;
use super::driver::Row;
use super::tree::Field;
use crate::button::IconButton;
use crate::empty_state::EmptyState;
use crate::menu::{self, Item};
use crate::pal;
use crate::table::{self, Order};
use crate::theme::table::ROW;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use egui::{
    Align, Event, Id, Key, Label, Layout, Modifiers, Rect, RichText, Role, Sense, Stroke, Ui,
    UiBuilder, WidgetInfo, vec2,
};
use egui_extras::{Column, TableBuilder, TableRow};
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

/// A cell that is being changed, by its row and column in the table.
pub(super) struct Typing {
    pub(super) row: usize,
    pub(super) column: usize,
    pub(super) text: String,
    /// It does not have the keyboard yet.
    pub(super) fresh: bool,
}

/// What a changed cell had before, which can be `NULL`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Was<'a>(pub(super) Option<&'a str>);

/// What a page of a table adds to the rows.
pub(super) struct Page<'a> {
    /// The rows come in this order.
    pub(super) order: Ordered,
    /// How many rows are before the page.
    pub(super) first: usize,
    pub(super) typing: &'a mut Option<Typing>,
    /// What a changed cell had before.
    pub(super) was: &'a dyn Fn(usize, usize) -> Option<Was<'a>>,
    /// Whether the cell can be changed.
    pub(super) open: &'a dyn Fn(usize, usize) -> bool,
}

/// What a person does with a page of a table.
#[derive(Debug, PartialEq)]
pub(super) enum Act {
    /// Orders the rows by this column.
    Order(usize, Order),
    /// Begins to change a cell.
    Type(usize, usize),
    /// Ends that with this text.
    Put(usize, usize, Option<String>),
    /// Ends it and leaves the cell as it was.
    Leave,
}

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

    /// The chosen cell, by its row and column in the table.
    pub(super) fn chosen(&self) -> Option<(usize, usize)> {
        let (at, column) = self.chosen?;
        Some((*self.shown.get(at)?, column))
    }

    /// The chosen row is at another place now, or is gone.
    pub(super) fn follow(&mut self, row: Option<usize>) {
        self.made = None;
        self.chosen = self.chosen.and_then(|(_, column)| Some((row?, column)));
    }

    /// Chooses nothing, as other rows come.
    pub(super) fn leave(&mut self) {
        self.chosen = None;
        self.made = None;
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

/// The order after a press of this title.
fn pressed_title(now: Ordered, column: usize, numbers: bool) -> (usize, Order) {
    let first = if numbers { Order::Down } else { Order::Up };
    match now {
        Some((at, Order::Up)) if at == column => (column, Order::Down),
        Some((at, Order::Down)) if at == column => (column, Order::Up),
        _ => (column, first),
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
pub(super) fn as_json(table: &Table, row: &Row) -> String {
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
pub(super) fn show(
    ui: &mut Ui,
    table: &Table,
    fields: Option<&[Field]>,
    view: &mut View,
    mut page: Option<Page<'_>>,
) -> Option<Act> {
    view.update(table);
    let mut act = None;
    let whole = ui.available_rect_before_wrap();
    let beside = view.chosen.is_some() && whole.width() >= LEAST_ROWS + DETAILS;
    let (rows, details) = if beside {
        whole.split_left_right_at_x(whole.right() - DETAILS)
    } else {
        (whole, Rect::NOTHING)
    };
    let id = ui.unique_id().with("result-rows");
    if let Some(cell) = keys(ui, rows, id, table, view)
        && page
            .as_ref()
            .is_some_and(|page| (page.open)(cell.0, cell.1))
    {
        act = Some(Act::Type(cell.0, cell.1));
    }
    let builder = UiBuilder::new().max_rect(rows).id_salt("result-rows");
    let mut inner = ui.new_child(builder);
    inner.set_clip_rect(rows.intersect(ui.clip_rect()));
    if view.shown.is_empty() && !table.rows.is_empty() {
        EmptyState::new(MenuIcon::Search, t!("database.result.no_match"))
            .about(t!("database.result.no_match.about"))
            .show(&mut inner);
    } else {
        let (pressed, done) = grid(&mut inner, table, fields, view, page.as_mut());
        if pressed || matches!(done, Some(Act::Put(..) | Act::Leave)) {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        act = done.or(act);
    }
    if beside {
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().rect_filled(details, 0.0, pal().side);
        ui.painter().vline(details.left(), details.y_range(), line);
        let builder = UiBuilder::new()
            .max_rect(details.shrink2(vec2(12.0, 4.0)))
            .id_salt("result-values");
        values(&mut ui.new_child(builder), table, view, page.as_ref());
    }
    ui.allocate_rect(whole, Sense::hover());
    act
}

/// The rows are one stop of Tab. The arrows go from cell to cell in them. Gives back the cell, by
/// its row and column in the table, when Enter was pressed in it.
fn keys(ui: &Ui, rect: Rect, id: Id, table: &Table, view: &mut View) -> Option<(usize, usize)> {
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
        return None;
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
    let begins = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
    view.chosen().filter(|_| begins)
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

/// What was done in the rows.
#[derive(Default)]
struct Done {
    /// A cell was pressed: its place and column.
    pressed: Option<(usize, usize)>,
    title: Option<(usize, bool)>,
    act: Option<Act>,
    /// The cell that is being changed was in view.
    typing: bool,
}

/// The name, the type and whether it has numbers.
type Title<'a> = (&'a str, &'a str, bool);

/// The rows in view, which are the only ones laid out. Says whether a cell was pressed.
#[expect(
    clippy::disallowed_methods,
    reason = "one of the few places that lay out a table"
)]
fn grid(
    ui: &mut Ui,
    table: &Table,
    fields: Option<&[Field]>,
    view: &mut View,
    mut page: Option<&mut Page<'_>>,
) -> (bool, Option<Act>) {
    let columns: Vec<Title<'_>> = table
        .columns
        .iter()
        .enumerate()
        .map(|(at, name)| (name.as_str(), kind(fields, name), numeric(table, at)))
        .collect();
    let mut done = Done::default();
    let ordered = page.as_ref().map_or(view.order, |page| page.order);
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
                        let order = ordered.filter(|(column, _)| *column == at);
                        let order = order.map(|(_, order)| order);
                        header.col(|ui| {
                            let title_cell =
                                table::sortable_with(ui, (name, kind), *numbers, order);
                            if title_cell.clicked() {
                                done.title = Some((at, *numbers));
                            }
                        });
                    }
                })
                .body(|body| {
                    body.rows(ROW, view.shown.len(), |mut row| {
                        line(
                            &mut row,
                            table,
                            view,
                            &columns,
                            page.as_deref_mut(),
                            &mut done,
                        );
                    });
                });
        });
    if let Some((column, numbers)) = done.title {
        let order = pressed_title(ordered, column, numbers);
        if page.is_some() {
            done.act = Some(Act::Order(order.0, order.1));
        } else {
            view.order = Some(order);
        }
    }
    if let Some(typing) = page.and_then(|page| page.typing.as_ref())
        && !done.typing
        && done.act.is_none()
    {
        // It is scrolled away, and nothing would get the keys.
        done.act = Some(Act::Put(
            typing.row,
            typing.column,
            Some(typing.text.clone()),
        ));
    }
    if done.pressed.is_some() {
        view.chosen = done.pressed;
    }
    (done.pressed.is_some(), done.act)
}

/// A row: its number and its values.
fn line(
    row: &mut TableRow<'_, '_>,
    table: &Table,
    view: &View,
    columns: &[Title<'_>],
    mut page: Option<&mut Page<'_>>,
    done: &mut Done,
) {
    let at = row.index();
    let here = view.shown[at];
    let values = &table.rows[here];
    let chosen = view.chosen.filter(|(row, _)| *row == at);
    let first = page.as_ref().map_or(0, |page| page.first);
    row.set_selected(chosen.is_some());
    let (_, number) = row.col(|ui| {
        table::aligned(ui, true, |ui| {
            let number = RichText::new((first + at + 1).to_string());
            let number = number.size(text::CAPTION).color(pal().muted);
            ui.add(Label::new(number).selectable(false));
        });
    });
    if number.clicked() {
        done.pressed = Some((at, chosen.map_or(0, |(_, column)| column)));
    }
    for (column, (_, _, numbers)) in columns.iter().enumerate() {
        let value = values.get(column).and_then(Option::as_deref);
        let mut typed = None;
        let (_, cell) = row.col(|ui| {
            let rect = ui.max_rect().expand2(vec2(5.0, 1.0));
            if let Some(page) = page.as_deref_mut() {
                let typing = page.typing.as_mut();
                if let Some(typing) =
                    typing.filter(|typing| (typing.row, typing.column) == (here, column))
                {
                    done.typing = true;
                    typed = field_in(ui, rect, typing, columns[column].0, *numbers);
                    return;
                }
                if (page.was)(here, column).is_some() {
                    changed_mark(ui, rect);
                }
            }
            if chosen.is_some_and(|(_, at)| at == column) {
                let line = Stroke::new(1.0_f32, pal().accent);
                let inside = egui::StrokeKind::Inside;
                ui.painter().rect_stroke(rect, 3.0, line, inside);
            }
            table::value_cell(ui, value, *numbers);
        });
        if typed.is_some() {
            done.act = typed;
            continue;
        }
        if cell.clicked() || cell.secondary_clicked() {
            done.pressed = Some((at, column));
        }
        let Some(page) = page.as_deref() else {
            continue;
        };
        if cell.double_clicked() && (page.open)(here, column) {
            done.act = Some(Act::Type(here, column));
        }
        menu::context(&cell).show(|ui| {
            let act = cell_menu(ui, page, (here, column), value);
            done.act = act.or(done.act.take());
        });
    }
}

/// A changed cell is tinted and has a bar, which is not only a color.
fn changed_mark(ui: &Ui, rect: Rect) {
    let tint = pal().amber.gamma_multiply(0.18);
    ui.painter().rect_filled(rect, 3.0, tint);
    let bar = Rect::from_min_size(rect.min, vec2(2.0, rect.height()));
    ui.painter().rect_filled(bar, 0.0, pal().amber);
}

/// The field in the place of a cell. Enter and a click elsewhere keep the text, Escape does not.
#[expect(
    clippy::disallowed_methods,
    reason = "a cell is lower than a field of the forms"
)]
fn field_in(
    ui: &mut Ui,
    rect: Rect,
    typing: &mut Typing,
    name: &str,
    numbers: bool,
) -> Option<Act> {
    let place = (typing.row, typing.column);
    ui.painter().rect_filled(rect, 4.0, pal().base);
    let line = Stroke::new(1.5_f32, pal().accent);
    let inside = egui::StrokeKind::Inside;
    ui.painter().rect_stroke(rect, 4.0, line, inside);
    let align = if numbers { Align::Max } else { Align::Min };
    let edit = egui::TextEdit::singleline(&mut typing.text)
        .frame(egui::Frame::NONE)
        .font(egui::TextStyle::Monospace)
        .align(egui::Align2([align, Align::Center]))
        .min_size(ui.available_size())
        .desired_width(f32::INFINITY);
    let response = ui.add_sized(ui.available_size(), edit);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    if std::mem::take(&mut typing.fresh) {
        response.request_focus();
        let end = egui::text::CCursor::new(typing.text.chars().count());
        let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
        let whole = egui::text::CCursorRange::two(egui::text::CCursor::default(), end);
        state.cursor.set_char_range(Some(whole));
        state.store(ui.ctx(), response.id);
        return None;
    }
    if !response.lost_focus() {
        return None;
    }
    if ui.input(|input| input.key_pressed(Key::Escape)) {
        return Some(Act::Leave);
    }
    Some(Act::Put(place.0, place.1, Some(typing.text.clone())))
}

fn cell_menu(
    ui: &mut Ui,
    page: &Page<'_>,
    (row, column): (usize, usize),
    value: Option<&str>,
) -> Option<Act> {
    let mut act = None;
    let copy = Item::new(t!("database.table.copy_cell")).icon(MenuIcon::Copy);
    if copy.chosen(ui) {
        ui.copy_text(value.unwrap_or_default().to_owned());
    }
    if !(page.open)(row, column) {
        return None;
    }
    let change = Item::new(t!("database.table.change_cell")).icon(MenuIcon::Pencil);
    if change.chosen(ui) {
        act = Some(Act::Type(row, column));
    }
    if value.is_some() && Item::new(t!("database.table.set_null")).chosen(ui) {
        act = Some(Act::Put(row, column, None));
    }
    if let Some(Was(was)) = (page.was)(row, column) {
        let undo = Item::new(t!("database.table.undo_cell")).icon(MenuIcon::Undo);
        if undo.chosen(ui) {
            act = Some(Act::Put(row, column, was.map(str::to_owned)));
        }
    }
    act
}

/// The values of the chosen row, whole and below each other.
fn values(ui: &mut Ui, table: &Table, view: &mut View, page: Option<&Page<'_>>) {
    let Some((at, _)) = view.chosen else {
        return;
    };
    let Some(here) = view.shown.get(at).copied() else {
        return;
    };
    let row = &table.rows[here];
    let first = page.map_or(0, |page| page.first);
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
            let title = t!("database.result.row", number = first + at + 1);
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
            ui.spacing_mut().interact_size.y = 0.0;
            for (at, (column, value)) in table.columns.iter().zip(row).enumerate() {
                let small = |text: &str| RichText::new(text).size(text::CAPTION).color(pal().muted);
                let was = page.and_then(|page| (page.was)(here, at));
                let top = ui.cursor().min;
                ui.horizontal(|ui| {
                    ui.label(small(column));
                    if let Some(Was(was)) = was {
                        let was = t!("database.table.was", value = was.unwrap_or("NULL"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(Label::new(small(&was)).truncate());
                        });
                    }
                });
                let value = table::value(value.as_deref());
                let value = ui.add(Label::new(value).wrap().selectable(true));
                if was.is_some() {
                    let bar = Rect::from_min_max(top, value.rect.left_bottom());
                    let bar = bar.translate(vec2(-7.0, 0.0)).with_max_x(top.x - 5.0);
                    ui.painter().rect_filled(bar, 0.0, pal().amber);
                }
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
        view.order = Some(pressed_title(view.order, 0, true));
        view.update(&table);
        assert_eq!(view.shown, [2, 0, 1]);
        view.order = Some(pressed_title(view.order, 0, true));
        view.update(&table);
        assert_eq!(view.shown, [0, 2, 1]);
        view.order = Some(pressed_title(view.order, 1, false));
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
        view.order = Some(pressed_title(view.order, 0, true));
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
