//! The rows of a table: the filter above them, and below them which ones they are or what waits
//! to be saved.

use super::super::grid::{self, Act, Typing};
use super::super::{Kind, Table};
use super::{Action, BAR, EDGE, Filter, PAGE, Page};
use crate::button::{ActionButton, IconButton};
use crate::chrome::bottom_border;
use crate::drop_down::DropDown;
use crate::empty_state::EmptyState;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::table::{self, Order};
use crate::text_field::TextField;
use crate::theme::{control, text};
use crate::ui::menu_icons::MenuIcon;
use crate::{Ui, pal};
use egui::{Align, Label, Layout, Rect, RichText, Sense, Stroke, UiBuilder, pos2, vec2};
use syntect::highlighting::Theme;
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// The colors of SQL.
pub(super) type Code<'a> = Option<(&'a SyntaxReference, &'a SyntaxSet, &'a Theme)>;

/// The line below the rows, and the bar in its place while there are changes.
const FOOT: f32 = 30.0;
const CHANGES: f32 = 44.0;
/// In less width the button of the agent is an icon.
const NARROW: f32 = 560.0;

/// How the rows are written for somewhere else.
#[derive(Clone, Copy)]
enum Format {
    Csv,
    Tsv,
    Json,
}

impl Page {
    pub(super) fn rows_part(&mut self, ui: &mut Ui, code: Code<'_>) -> Option<Action> {
        let mut action = self.bar(ui);
        let whole = ui.available_rect_before_wrap();
        if self.rows.is_none() {
            if self.job.is_some() {
                EmptyState::loading(t!("database.table.reading")).show(ui);
            }
            return action;
        }
        let foot = if self.changes.is_empty() {
            FOOT
        } else {
            CHANGES
        };
        let (rows, foot) = whole.split_top_bottom_at_y(whole.bottom() - foot);
        let mut inner = ui.new_child(UiBuilder::new().max_rect(rows).id_salt("table-rows"));
        if self.rows.as_ref().is_some_and(|rows| rows.cut) {
            Message::warning(t!("database.table.cut")).show(&mut inner);
        }
        if self.table().rows.is_empty() {
            let title = if self.shown.filter.is_some() {
                t!("database.result.no_match")
            } else {
                t!("database.table.empty")
            };
            EmptyState::new(MenuIcon::Table, title).show(&mut inner);
        } else {
            action = self.grid(&mut inner).or(action);
        }
        action = if self.changes.is_empty() {
            self.foot(ui, foot).or(action)
        } else {
            self.changes_bar(ui, foot, code).or(action)
        };
        ui.allocate_rect(whole, Sense::hover());
        action
    }

    /// The filter at the left, and what can be done with the rows at the right.
    fn bar(&mut self, ui: &mut Ui) -> Option<Action> {
        let size = vec2(ui.available_width(), BAR);
        let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
        bottom_border(ui, bar, pal().line);
        let place = UiBuilder::new()
            .max_rect(bar.shrink2(vec2(EDGE, 0.0)))
            .layout(Layout::left_to_right(Align::Center));
        let ready = self.job.is_none();
        let mut action = None;
        ui.scope_builder(place, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().interact_size.y = control::TOOLBAR;
            if let Some(rows) = &self.rows {
                let columns = rows.table.columns.iter();
                let columns = columns.map(|name| (name.clone(), name.clone()));
                let changed = DropDown::new(t!("database.table.filter_column"), columns)
                    .toolbar()
                    .width(112.0)
                    .show(ui, &mut self.column);
                ui.label(RichText::new("=").color(pal().muted));
                let field = TextField::new(&mut self.value)
                    .toolbar()
                    .width((bar.width() * 0.2).clamp(90.0, 220.0))
                    .hint(t!("database.table.value"))
                    .name(t!("database.table.value"));
                let field = ui.add(field);
                let enter =
                    field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let applied = self.wanted.filter.is_some();
                if (enter || changed && applied) && self.apply_filter() {
                    action = Some(Action::Load);
                }
                let clear = IconButton::new(MenuIcon::X, t!("database.table.clear_filter"));
                if applied && ui.add(clear.enabled(ready)).clicked() {
                    self.value.clear();
                    self.apply_filter();
                    action = Some(Action::Load);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                action = self.more_menu(ui).or(action.take());
                let refresh = IconButton::new(MenuIcon::Refresh, t!("database.table.refresh"));
                if ui.add(refresh.enabled(ready)).clicked() {
                    action = Some(Action::Reload);
                }
                action = self.agent_menu(ui, bar.width() < NARROW).or(action.take());
            });
        });
        action
    }

    /// Takes the filter of the bar. False when it is the one that is there.
    fn apply_filter(&mut self) -> bool {
        if self.job.is_some() {
            return false;
        }
        let filter = (!self.value.is_empty()).then(|| Filter {
            column: self.column.clone(),
            value: self.value.clone(),
        });
        if filter == self.wanted.filter {
            return false;
        }
        self.wanted.filter = filter;
        self.wanted.page = 0;
        true
    }

    /// What the agent gets is chosen, as the rows can be private.
    fn agent_menu(&self, ui: &mut Ui, narrow: bool) -> Option<Action> {
        let mut action = None;
        let title = t!("database.table.to_agent");
        let contents = |ui: &mut Ui| {
            let ddl = self.structure.as_ref().map(|structure| &structure.ddl);
            if let Some(ddl) = ddl.filter(|ddl| !ddl.is_empty())
                && Item::new(t!("database.table.structure"))
                    .icon(MenuIcon::Columns)
                    .chosen(ui)
            {
                action = Some(Action::Attach(ddl.clone()));
            }
            let table = self.table();
            if let Some((row, _)) = self.view.chosen() {
                let number = self.shown.page * PAGE + row + 1;
                let label = t!("database.result.row", number = number);
                if Item::new(label).icon(MenuIcon::List).chosen(ui) {
                    let text = grid::as_json(&table, &table.rows[row]);
                    action = Some(Action::Attach(text));
                }
            }
            let all = Item::new(t!("database.table.page_rows")).icon(MenuIcon::Table);
            if !table.rows.is_empty() && all.chosen(ui) {
                action = Some(Action::Attach(written(Format::Csv, &table)));
            }
        };
        if narrow {
            let button = ui.add(IconButton::new(MenuIcon::Agent, title));
            menu::below(&button).show(contents);
        } else {
            let button = ActionButton::quiet(title).toolbar().icon(MenuIcon::Agent);
            button.menu(ui, contents);
        }
        action
    }

    fn more_menu(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let more = ui.add(IconButton::new(MenuIcon::Dots, t!("database.table.more")));
        menu::below(&more).show(|ui| {
            let table = self.table();
            let formats = [
                (Format::Csv, "CSV"),
                (Format::Tsv, "TSV"),
                (Format::Json, "JSON"),
            ];
            for (format, name) in formats {
                let item = Item::new(t!("database.table.copy_rows", format = name));
                if item.icon(MenuIcon::Copy).chosen(ui) {
                    ui.copy_text(written(format, &table));
                }
            }
            if let Some((_, column)) = self.view.chosen() {
                let name = &table.columns[column];
                let item = Item::new(t!("database.table.copy_in", column = name));
                if item.icon(MenuIcon::Copy).chosen(ui) {
                    let values = table.rows.iter().filter_map(|row| row[column].as_deref());
                    let values: Vec<String> =
                        values.map(|value| self.literal(name, value)).collect();
                    ui.copy_text(format!("IN ({})", values.join(", ")));
                }
            }
            menu::separator(ui);
            if Item::new(t!("database.table.export")).chosen(ui) {
                action = Some(Action::Export);
            }
        });
        action
    }

    fn grid(&mut self, ui: &mut Ui) -> Option<Action> {
        let rows = self.rows.take()?;
        let mut typing = self.typing.take();
        let mut view = std::mem::take(&mut self.view);
        let order = self.shown.order.as_ref().and_then(|(name, order)| {
            let at = rows
                .table
                .columns
                .iter()
                .position(|column| column == name)?;
            Some((at, *order))
        });
        // What is being saved has to stay as it is.
        let editable = self.editable() && !self.writes();
        let page = grid::Page {
            order,
            first: self.shown.page * PAGE,
            typing: &mut typing,
            was: &|row, column| self.was(&rows.table, row, column),
            open: &|row, column| editable && self.change(&rows.table, row, column).is_some(),
        };
        let fields = (!self.fields.is_empty()).then_some(self.fields.as_slice());
        let act = grid::show(ui, &rows.table, fields, &mut view, Some(page));
        self.view = view;
        self.typing = typing;
        self.rows = Some(rows);
        match act? {
            Act::Order(column, order) => self.order_by(column, order),
            Act::Type(row, column) => {
                self.type_in(row, column);
                None
            }
            Act::Put(row, column, value) => {
                self.typing = None;
                self.put(row, column, value);
                None
            }
            Act::Leave => {
                self.typing = None;
                None
            }
        }
    }

    fn type_in(&mut self, row: usize, column: usize) {
        let table = self.table();
        let value = table.rows[row][column].clone().unwrap_or_default();
        // The field in a cell has one line.
        if value.contains('\n') {
            let change = self.change(&table, row, column);
            self.dialog =
                change.map(|change| super::Dialog::Long(row, column, change.column, value));
            return;
        }
        self.typing = Some(Typing {
            row,
            column,
            text: value,
            fresh: true,
        });
    }

    fn order_by(&mut self, column: usize, order: Order) -> Option<Action> {
        if self.job.is_some() {
            return None;
        }
        let name = self.table().columns.get(column)?.clone();
        self.wanted.order = Some((name, order));
        self.wanted.page = 0;
        Some(Action::Load)
    }

    /// Which rows there are, and how to go to the others.
    fn foot(&mut self, ui: &mut Ui, rect: Rect) -> Option<Action> {
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(rect.x_range(), rect.top(), line);
        let place = UiBuilder::new()
            .max_rect(rect.shrink2(vec2(EDGE, 0.0)))
            .layout(Layout::left_to_right(Align::Center));
        let mut ui = ui.new_child(place);
        ui.spacing_mut().item_spacing.x = 2.0;
        let rows = self.rows.as_ref()?;
        let (more, count, ms) = (rows.more, rows.table.rows.len(), rows.elapsed.as_millis());
        let (ready, page) = (self.job.is_none(), self.shown.page);
        let mut go = None;
        let previous = IconButton::new(MenuIcon::ChevronLeft, t!("database.table.previous"));
        if ui.add(previous.row().enabled(ready && page > 0)).clicked() {
            go = Some(page - 1);
        }
        let next = IconButton::new(MenuIcon::ChevronRight, t!("database.table.next"));
        if ui.add(next.row().enabled(ready && more)).clicked() {
            go = Some(page + 1);
        }
        ui.add_space(6.0);
        let small = |text: String| {
            let text = RichText::new(text).size(text::SMALL).color(pal().muted);
            Label::new(text).truncate().selectable(false)
        };
        ui.add(small(format!("{} \u{b7} {ms} ms", self.range(count, more))));
        let keys = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::C);
        let keys = ui.ctx().format_shortcut(&keys);
        let hint = if self.editable() {
            t!("database.table.keys_edit", keys = keys)
        } else {
            t!("database.result.keys", keys = keys)
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(small(hint.into_owned()));
        });
        self.wanted.page = go?;
        Some(Action::Load)
    }

    /// Which rows are on the page, and of how many, as well as that is known.
    fn range(&self, count: usize, more: bool) -> String {
        if count == 0 {
            return crate::i18n::plural("database.rows", 0);
        }
        let before = self.shown.page * PAGE;
        let (first, last) = (before + 1, before + count);
        if !more {
            return t!(
                "database.table.range",
                first = first,
                last = last,
                all = last
            )
            .into_owned();
        }
        let about = self
            .structure
            .as_ref()
            .and_then(|structure| structure.about);
        let about = about.filter(|_| self.shown.filter.is_none());
        let about = about.filter(|about| usize::try_from(*about).is_ok_and(|about| about > last));
        if let Some(all) = about {
            t!(
                "database.table.range_about",
                first = first,
                last = last,
                all = all
            )
        } else {
            t!("database.table.range_more", first = first, last = last)
        }
        .into_owned()
    }

    /// What is changed but not saved, in the place of the foot.
    fn changes_bar(&mut self, ui: &mut Ui, rect: Rect, code: Code<'_>) -> Option<Action> {
        ui.painter()
            .rect_filled(rect, 0.0, pal().amber.gamma_multiply(0.12));
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(rect.x_range(), rect.top(), line);
        let dot = pos2(rect.left() + EDGE + 4.0, rect.center().y);
        ui.painter().circle_filled(dot, 4.0, pal().amber);
        let place = UiBuilder::new()
            .max_rect(rect.shrink2(vec2(EDGE, 0.0)))
            .layout(Layout::right_to_left(Align::Center));
        let mut ui = ui.new_child(place);
        ui.spacing_mut().item_spacing.x = 8.0;
        let saving = self.writes();
        let ready = self.job.is_none();
        let mut action = None;
        let save = ActionButton::primary(t!("database.table.save")).toolbar();
        if ui.add(save.enabled(ready).busy(saving)).clicked() {
            action = Some(Action::Save);
        }
        let preview = ActionButton::secondary(t!("database.table.preview"))
            .toolbar()
            .icon(MenuIcon::Eye);
        preview.form(&mut ui, |ui| self.preview(ui, code));
        let discard = ActionButton::quiet(t!("database.table.discard")).toolbar();
        if ui.add(discard.enabled(ready)).clicked() {
            self.discard();
        }
        let count = crate::i18n::plural("database.table.changes", self.changes.len());
        let mut keys: Vec<_> = self.changes.iter().map(|change| &change.key).collect();
        keys.sort();
        keys.dedup();
        let inside = crate::i18n::plural("database.table.in_rows", keys.len());
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(18.0);
            let title = text::weighted(text::SMALL, text::SEMIBOLD, pal().ink);
            let title = egui::text::LayoutJob::single_section(format!("{count} {inside}"), title);
            ui.add(Label::new(title).truncate());
            let note = RichText::new(t!("database.table.not_saved")).size(text::SMALL);
            ui.add(Label::new(note.color(pal().muted)).truncate());
        });
        action
    }

    /// A value as it is written in a query.
    pub(super) fn literal(&self, column: &str, value: &str) -> String {
        let kind = self.fields.iter().find(|field| field.name == column);
        let kind = kind.map(|field| field.kind.to_lowercase());
        let number = kind.is_some_and(|kind| {
            ["int", "dec", "num", "float", "double", "real", "serial"]
                .iter()
                .any(|number| kind.contains(number))
        });
        if number && table::numeric(std::iter::once(Some(value))) {
            return value.to_owned();
        }
        let value = value.replace('\'', "''");
        if self.source.kind == Kind::Mysql {
            format!("'{}'", value.replace('\\', "\\\\"))
        } else {
            format!("'{value}'")
        }
    }
}

/// The rows with their titles, for a clipboard, a file or the agent.
fn written(format: Format, table: &Table) -> String {
    let quoted = |value: &str, mark: char| {
        if value.contains([mark, '"', '\n', '\r']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_owned()
        }
    };
    let mark = match format {
        Format::Json => {
            let rows = table.rows.iter().map(|row| grid::as_json(table, row));
            return format!("[{}]", rows.collect::<Vec<_>>().join(", "));
        }
        Format::Csv => ',',
        Format::Tsv => '\t',
    };
    let line = |values: &mut dyn Iterator<Item = &str>| {
        let values: Vec<String> = values.map(|value| quoted(value, mark)).collect();
        values.join(&mark.to_string())
    };
    let mut lines = vec![line(&mut table.columns.iter().map(String::as_str))];
    lines.extend(
        table
            .rows
            .iter()
            .map(|row| line(&mut row.iter().map(|value| value.as_deref().unwrap_or_default()))),
    );
    lines.join("\n")
}
