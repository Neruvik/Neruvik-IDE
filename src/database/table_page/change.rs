//! What changes in a table: cells, which wait on the page until they are saved, and indexes.

use super::super::grid::Was;
use super::super::{Kind, Table, quote_identifier};
use super::read::{IndexKind, Structure};
use super::{Action, Page};
use crate::button::{ActionButton, IconButton};
use crate::checkbox::Checkbox;
use crate::dialog::{Answer, Confirm, Form};
use crate::drop_down::DropDown;
use crate::text_field::TextField;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{Context, Ui, pal};
use egui::{Align, Label, Layout, RichText};
use neruvik_database::protocol::{CellChange, MysqlOperation, MysqlReply};
use std::fmt::Write as _;

/// A question over the page.
pub(super) enum Dialog {
    /// The page has changes that closing loses.
    Close,
    /// A cell with several lines: its row, its column and the name of that, and the text.
    Long(usize, usize, String, String),
    /// Someone else changed this cell, and it has this value now.
    Conflict(usize, Option<String>),
    Index(IndexDraft),
    DropIndex(String),
}

#[derive(Clone, Default)]
pub(super) struct IndexDraft {
    pub(super) name: String,
    /// The index that it takes the place of.
    pub(super) original: Option<String>,
    pub(super) unique: bool,
    /// The columns, and whether they go down.
    pub(super) columns: Vec<(String, bool)>,
}

/// Values of these types are not text, so a field cannot have them.
const BINARY: [&str; 7] = [
    "blob",
    "binary",
    "bit",
    "geometry",
    "point",
    "polygon",
    "linestring",
];

impl Structure {
    fn is_text(&self, name: &str) -> bool {
        self.column(name)
            .is_some_and(|column| !BINARY.iter().any(|kind| column.kind.contains(kind)))
    }

    /// What tells a row apart from all others.
    fn key_of(&self, table: &Table, row: usize) -> Option<Vec<(String, String)>> {
        let record = table.rows.get(row)?;
        let keys = self.keys().into_iter().map(|key| {
            let at = table.columns.iter().position(|name| name == key)?;
            Some((key.to_owned(), record.get(at)?.clone()?))
        });
        keys.collect()
    }
}

impl Page {
    pub(super) fn key(&self, table: &Table, row: usize) -> Option<Vec<(String, String)>> {
        let key = self.structure.as_ref()?.key_of(table, row)?;
        (!key.is_empty()).then_some(key)
    }

    /// Whether cells can be changed: that needs a way to find the row again.
    pub(super) fn editable(&self) -> bool {
        self.writable()
            && self.structure.as_ref().is_some_and(|structure| {
                let keys = structure.keys();
                structure.engine.as_deref() == Some("InnoDB")
                    && !keys.is_empty()
                    && keys.into_iter().all(|key| structure.is_text(key))
            })
    }

    /// The change of a cell, as it is now or as it would begin. `None` when it cannot be changed.
    pub(super) fn change(&self, table: &Table, row: usize, column: usize) -> Option<CellChange> {
        let structure = self.structure.as_ref()?;
        let name = table.columns.get(column)?;
        let about = structure.column(name)?;
        if about.key || about.extra.contains(" GENERATED") || !structure.is_text(name) {
            return None;
        }
        let key = structure.key_of(table, row)?;
        let known = self.changes.iter();
        let mut known = known.filter(|change| change.key == key && change.column == *name);
        if let Some(change) = known.next() {
            return Some(change.clone());
        }
        let original = table.rows.get(row)?.get(column)?.clone();
        Some(CellChange {
            key,
            column: name.clone(),
            value: original.clone(),
            original,
        })
    }

    /// What a changed cell has in the database.
    pub(super) fn was(&self, table: &Table, row: usize, column: usize) -> Option<Was<'_>> {
        if self.changes.is_empty() {
            return None;
        }
        let name = table.columns.get(column)?;
        let mut changes = self.changes.iter().filter(|change| change.column == *name);
        // The key is only needed for a column with changes.
        let first = changes.next()?;
        let key = self.structure.as_ref()?.key_of(table, row)?;
        let change = std::iter::once(first)
            .chain(changes)
            .find(|change| change.key == key)?;
        Some(Was(change.original.as_deref()))
    }

    /// Sets a cell on the page.
    pub(super) fn put(&mut self, row: usize, column: usize, value: Option<String>) {
        let change = self.change(&self.table(), row, column);
        let Some(mut change) = change else {
            return;
        };
        // The field of a cell with `NULL` is empty, and leaving it is no change.
        let untouched = change.value.is_none() && value.as_deref() == Some("");
        if untouched || change.value == value {
            return;
        }
        change.value.clone_from(&value);
        let same = |other: &CellChange| other.key == change.key && other.column == change.column;
        let at = self.changes.iter().position(same);
        match at {
            _ if change.original == change.value => self.changes.retain(|other| !same(other)),
            Some(at) => self.changes[at] = change,
            None => self.changes.push(change),
        }
        if let Some(rows) = &mut self.rows {
            rows.table.rows[row][column] = value;
        }
    }

    /// Shows the changes in the rows that were read.
    pub(super) fn put_changes(&mut self) {
        let Some(mut rows) = self.rows.take() else {
            return;
        };
        for change in &self.changes {
            self.set(&mut rows.table, change, change.value.clone());
        }
        self.rows = Some(rows);
    }

    /// Sets the cell of a change, when its row is on the page.
    fn set(&self, table: &mut Table, change: &CellChange, value: Option<String>) {
        let Some(structure) = &self.structure else {
            return;
        };
        let column = table.columns.iter().position(|name| *name == change.column);
        let row = (0..table.rows.len())
            .find(|row| structure.key_of(table, *row).as_ref() == Some(&change.key));
        if let (Some(row), Some(column)) = (row, column) {
            table.rows[row][column] = value;
        }
    }

    pub(super) fn discard(&mut self) {
        self.typing = None;
        self.error = None;
        let changes = std::mem::take(&mut self.changes);
        if let Some(mut rows) = self.rows.take() {
            for change in &changes {
                self.set(&mut rows.table, change, change.original.clone());
            }
            self.rows = Some(rows);
        }
    }

    pub(super) fn cells_operation(&self) -> Option<MysqlOperation> {
        Some(MysqlOperation::Edit {
            schema: self.structure.as_ref()?.schema.clone()?,
            table: self.table.name.clone(),
            cells: self.changes.clone(),
        })
    }

    pub(super) fn receive_cells(&mut self, reply: Result<MysqlReply, String>) -> Option<Action> {
        match reply {
            Ok(MysqlReply::Results(_)) => {
                self.changes.clear();
                return Some(Action::Load);
            }
            Ok(MysqlReply::Conflict { cell, current }) => {
                self.dialog = Some(Dialog::Conflict(cell, current));
            }
            Ok(MysqlReply::MissingRow) => {
                self.error = Some(t!("database.table.row_gone").into_owned());
            }
            Err(error) => self.error = Some(error),
        }
        None
    }

    /// The statements that the changes become.
    pub(super) fn statements(&self) -> String {
        let table = self.quoted();
        let name = |column: &str| quote_identifier(column, self.source.kind);
        let mut sql = String::new();
        for change in &self.changes {
            let value = |value: Option<&String>| {
                value.map_or_else(
                    || "NULL".to_owned(),
                    |value| self.literal(&change.column, value),
                )
            };
            let column = name(&change.column);
            let keys = change.key.iter();
            let mut rows: Vec<String> = keys
                .map(|(key, value)| format!("{} = {}", name(key), self.literal(key, value)))
                .collect();
            rows.push(match &change.original {
                Some(_) => format!("{column} = {}", value(change.original.as_ref())),
                None => format!("{column} IS NULL"),
            });
            if !sql.is_empty() {
                sql.push_str("\n\n");
            }
            let value = value(change.value.as_ref());
            let rows = rows.join(" AND ");
            let _ = write!(sql, "UPDATE {table} SET {column} = {value}\nWHERE {rows};");
        }
        sql
    }

    /// The statements in a window above the button.
    pub(super) fn preview(&self, ui: &mut Ui, code: super::rows::Code<'_>) {
        ui.set_width(400.0);
        ui.add_space(2.0);
        let sql = self.statements();
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.horizontal(|ui| {
            let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
            let title = t!("database.table.preview.title").into_owned();
            ui.add(Label::new(egui::text::LayoutJob::single_section(
                title, format,
            )));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let copy = IconButton::new(MenuIcon::Copy, t!("database.table.preview.copy"));
                if ui.add(copy).clicked() {
                    ui.copy_text(sql.clone());
                }
            });
        });
        egui::Frame::new()
            .fill(pal().base)
            .stroke(egui::Stroke::new(1.0_f32, pal().line))
            .corner_radius(crate::theme::radius::SMALL)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                egui::ScrollArea::both().max_height(220.0).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.add(super::structure::sql_label(&sql, code));
                });
            });
        let note = RichText::new(t!("database.table.preview.note")).size(text::SMALL);
        ui.label(note.color(pal().muted));
    }

    /// The question over the page, when there is one.
    pub(super) fn dialog_ui(&mut self, ctx: &Context) -> Option<Action> {
        let mut dialog = self.dialog.take()?;
        let answer = dialog.show(ctx, self);
        let Some(answer) = answer else {
            self.dialog = Some(dialog);
            return None;
        };
        match (dialog, answer) {
            (Dialog::Close, Answer::Confirm) => Some(Action::Close),
            (Dialog::Long(row, column, _, value), Answer::Confirm) => {
                self.put(row, column, Some(value));
                None
            }
            (Dialog::Conflict(cell, current), Answer::Confirm) => {
                self.changes.get_mut(cell)?.original = current;
                Some(Action::Save)
            }
            (Dialog::Conflict(cell, current), Answer::Alternative) => {
                if cell < self.changes.len() {
                    let change = self.changes.remove(cell);
                    if let Some(mut rows) = self.rows.take() {
                        self.set(&mut rows.table, &change, current);
                        self.rows = Some(rows);
                    }
                }
                None
            }
            (Dialog::Index(draft), Answer::Confirm) => {
                draft.statement(&self.quoted()).map(Action::Index)
            }
            (Dialog::DropIndex(name), Answer::Confirm) => {
                Some(Action::Index(drop_statement(&self.quoted(), &name)))
            }
            _ => None,
        }
    }
}

fn drop_statement(table: &str, index: &str) -> String {
    let index = quote_identifier(index, Kind::Mysql);
    format!("ALTER TABLE {table} DROP INDEX {index}")
}

/// A statement in a dialog.
fn statement_label(ui: &mut Ui, sql: &str) {
    ui.add_space(6.0);
    let sql = RichText::new(sql).monospace().size(text::SMALL);
    ui.add(Label::new(sql.color(pal().muted)).wrap());
}

impl Dialog {
    fn show(&mut self, ctx: &Context, page: &Page) -> Option<Answer> {
        match self {
            Self::Close => Confirm::new(
                "table-close",
                t!("database.table.close.title"),
                t!("database.table.discard"),
            )
            .danger()
            .show(ctx, |ui| {
                ui.label(t!("database.table.close.about", table = page.table.name));
            }),
            Self::Long(_, _, name, value) => Confirm::new(
                "table-long-cell",
                t!("database.table.long.title", column = name),
                t!("database.table.long.keep"),
            )
            .icon(MenuIcon::Pencil)
            .width(560.0)
            .show_form(ctx, |ui, form| {
                form.text(ui, TextField::new(value).code().rows(10).name(&*name));
            }),
            Self::Conflict(cell, current) => {
                let change = page.changes.get(*cell)?;
                let shown = |value: Option<&str>| value.unwrap_or("NULL").to_owned();
                let lines = [
                    (
                        t!("database.table.conflict.before"),
                        change.original.as_deref(),
                    ),
                    (t!("database.table.conflict.now"), current.as_deref()),
                    (t!("database.table.conflict.mine"), change.value.as_deref()),
                ];
                Confirm::new(
                    "table-conflict",
                    t!("database.table.conflict.title", column = change.column),
                    t!("database.table.conflict.save"),
                )
                .caution()
                .alternative(t!("database.table.conflict.take"))
                .show(ctx, |ui| {
                    for (name, value) in lines {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(name).color(pal().muted));
                            let value = RichText::new(shown(value)).monospace();
                            ui.add(Label::new(value).truncate());
                        });
                    }
                })
            }
            Self::Index(draft) => draft.show(ctx, page),
            Self::DropIndex(name) => {
                let sql = drop_statement(&page.quoted(), name);
                Confirm::new(
                    "table-drop-index",
                    t!("database.table.index.drop.title", name = name),
                    t!("database.table.index.drop"),
                )
                .danger()
                .show(ctx, |ui| statement_label(ui, &sql))
            }
        }
    }
}

impl IndexDraft {
    fn show(&mut self, ctx: &Context, page: &Page) -> Option<Answer> {
        let statement = self.statement(&page.quoted());
        let title = if self.original.is_some() {
            t!("database.table.index.change")
        } else {
            t!("database.table.index.new")
        };
        Confirm::new("table-index", title, t!("database.table.index.save"))
            .icon(MenuIcon::List)
            .width(480.0)
            .enabled(statement.is_some())
            .show_form(ctx, |ui, form| {
                self.fields(ui, form, page);
                if let Some(sql) = &statement {
                    statement_label(ui, sql);
                } else {
                    ui.add_space(6.0);
                    let hint = RichText::new(t!("database.table.index.incomplete"));
                    ui.label(hint.size(text::SMALL).color(pal().muted));
                }
            })
    }

    fn fields(&mut self, ui: &mut Ui, form: &mut Form, page: &Page) {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(4.0);
        form.line(
            ui,
            TextField::new(&mut self.name)
                .hint(t!("database.table.index.name"))
                .name(t!("database.table.index.name")),
        );
        ui.add(Checkbox::new(
            &mut self.unique,
            t!("database.table.index.unique"),
        ));
        let columns = page.structure.as_ref().map(|structure| &structure.columns);
        let names: Vec<&str> = columns
            .into_iter()
            .flatten()
            .map(|column| column.name.as_str())
            .collect();
        let (mut swap, mut remove) = (None, None);
        let count = self.columns.len();
        for (at, (name, down)) in self.columns.iter_mut().enumerate() {
            ui.push_id(at, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let options = names.iter().map(|name| ((*name).to_owned(), *name));
                    let title = t!("database.table.index.column", number = at + 1);
                    DropDown::new(title, options).width(180.0).show(ui, name);
                    ui.add(Checkbox::new(down, t!("database.table.index.down")));
                    let up = IconButton::new(MenuIcon::ArrowUp, t!("database.table.index.sooner"));
                    if ui.add(up.enabled(at > 0)).clicked() {
                        swap = Some((at, at - 1));
                    }
                    let later = t!("database.table.index.later");
                    let later = IconButton::new(MenuIcon::ArrowDown, later);
                    if ui.add(later.enabled(at + 1 < count)).clicked() {
                        swap = Some((at, at + 1));
                    }
                    let without = t!("database.table.index.without", name = name);
                    if ui.add(IconButton::close(without)).clicked() {
                        remove = Some(at);
                    }
                });
            });
        }
        if let Some((one, other)) = swap {
            self.columns.swap(one, other);
        }
        if let Some(at) = remove {
            self.columns.remove(at);
        }
        let mut free = names
            .iter()
            .filter(|name| !self.columns.iter().any(|(used, _)| used == *name));
        let add = ActionButton::secondary(t!("database.table.index.add"))
            .toolbar()
            .icon(MenuIcon::Plus);
        if let Some(next) = free.next()
            && ui.add(add).clicked()
        {
            self.columns.push(((*next).to_owned(), false));
        }
    }

    /// `None` until it has a name and columns that are not the same.
    pub(super) fn statement(&self, table: &str) -> Option<String> {
        let name = self.name.trim();
        let twice =
            |at: usize, name: &String| self.columns[..at].iter().any(|(used, _)| used == name);
        if name.is_empty()
            || name.eq_ignore_ascii_case("PRIMARY")
            || self.columns.is_empty()
            || (self.columns.iter().enumerate()).any(|(at, (name, _))| twice(at, name))
        {
            return None;
        }
        let quoted = |name: &str| quote_identifier(name, Kind::Mysql);
        let drop = self.original.as_ref();
        let drop = drop.map_or_else(String::new, |name| format!("DROP INDEX {}, ", quoted(name)));
        let unique = if self.unique { "UNIQUE " } else { "" };
        let columns = self.columns.iter().map(|(name, down)| {
            let way = if *down { "DESC" } else { "ASC" };
            format!("{} {way}", quoted(name))
        });
        let columns = columns.collect::<Vec<_>>().join(", ");
        let name = quoted(name);
        Some(format!(
            "ALTER TABLE {table} {drop}ADD {unique}INDEX {name} USING BTREE ({columns})"
        ))
    }
}

impl From<&super::read::Index> for IndexDraft {
    fn from(index: &super::read::Index) -> Self {
        Self {
            name: index.name.clone(),
            original: Some(index.name.clone()),
            unique: index.kind == IndexKind::Unique,
            columns: index.columns.clone(),
        }
    }
}
