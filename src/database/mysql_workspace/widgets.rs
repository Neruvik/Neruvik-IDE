use super::actions::{Action, IndexDraft, Modal, button};
use super::{
    CellChange, Kind, MysqlResult, PAGE, RichText, Source, Tab, TableName, Ui, View, field, value,
};
use crate::link::Link;
use crate::list_row::ListRow;
use crate::menu::{self, Item};
use crate::section::SectionHeader;
use crate::ui::menu_icons::MenuIcon;
use crate::{
    badge::{Badge, Tone},
    button::ActionButton,
    chrome::text_cell,
    message::Message,
    pal,
    tabs::{self, TabStrip},
    text_field::TextField,
    theme::{self, control, row, text},
};
use egui::{Align, Align2, FontId, Layout, ScrollArea, pos2};
use egui_extras::{Column, TableBuilder};
use std::path::PathBuf;

/// A cell of the result, which can be selected with others.
#[expect(
    clippy::disallowed_methods,
    reason = "the shared components have no cell of a table"
)]
fn grid_cell(ui: &mut Ui, selected: bool, text: RichText) -> egui::Response {
    ui.selectable_label(selected, text)
}

impl View {
    pub(super) fn navigation(&mut self, ui: &mut Ui, sources: &[Source]) -> Option<Action> {
        ui.heading("Databases");
        let unlocked = self.job.is_none() && self.changes.is_empty();
        let mut action = None;
        ui.add_enabled_ui(unlocked, |ui| {
            let mut selected = self
                .source
                .as_ref()
                .map_or_default(|source| source.name.clone());
            let old = selected.clone();
            crate::drop_down::DropDown::new(
                "MySQL source",
                sources
                    .iter()
                    .filter(|source| source.kind == Kind::Mysql)
                    .map(|source| (source.name.clone(), source.name.as_str())),
            )
            .show(ui, &mut selected);
            if selected != old {
                action = sources
                    .iter()
                    .find(|source| source.name == selected)
                    .cloned()
                    .map(Action::Source);
            }
            TabStrip::new(
                "MySQL navigation",
                [(false, "Objects"), (true, "SQL files")],
            )
            .show(ui, &mut self.sql_files);
            if self.sql_files {
                if button(ui, "New SQL file") {
                    action = Some(Action::NewFile);
                }
            } else {
                ui.add(TextField::search(&mut self.search).hint("Search tables and views"));
                if button(ui, "Refresh objects") {
                    action = Some(Action::Objects);
                }
            }
        });
        if !self.sql_files {
            ui.add_enabled_ui(unlocked, |ui| {
                if let Some(tree_action) = self.object_tree(ui) {
                    action = Some(tree_action);
                }
            });
        }
        if ui
            .add_enabled(
                unlocked,
                ActionButton::secondary("Edit connection").toolbar(),
            )
            .clicked()
        {
            action = Some(Action::EditSource);
        }
        action
    }

    pub(super) fn files(&self, ui: &mut Ui, files: &[PathBuf]) -> Option<Action> {
        if !self.sql_files {
            return None;
        }
        let mut action = None;
        ScrollArea::vertical()
            .id_salt("mysql-files")
            .max_height(240.0)
            .show(ui, |ui| {
                for path in files {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    if ui.add(Link::new(name)).clicked() {
                        action = Some(Action::OpenFile(path.clone()));
                    }
                }
            });
        action
    }

    fn object_tree(&self, ui: &mut Ui) -> Option<Action> {
        let objects = self.objects.as_ref()?;
        let mut action = None;
        let needle = self.search.to_lowercase();
        let bytes: u64 = objects
            .rows
            .iter()
            .filter_map(|row| field(row, 3)?.parse::<u64>().ok())
            .fold(0, u64::saturating_add);
        if let Some(schema) = value(objects, 0, 0) {
            ui.label(format!("{schema} · {}", size(bytes)));
        }
        if objects.truncated {
            ui.label("Object list truncated.");
        }
        ScrollArea::vertical()
            .id_salt("mysql-objects")
            .max_height((ui.available_height() - 65.0).max(100.0))
            .show(ui, |ui| {
                for (kind, title) in [("BASE TABLE", "Tables"), ("VIEW", "Views")] {
                    SectionHeader::new(title).fold(ui, title, true, |ui| {
                        for row in &objects.rows {
                            let (Some(schema), Some(name)) = (field(row, 0), field(row, 1)) else {
                                continue;
                            };
                            if field(row, 2) != Some(kind) || !name.to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            let table = TableName {
                                schema: Some(schema.into()),
                                name: name.into(),
                            };
                            let bytes = field(row, 3).and_then(|bytes| bytes.parse().ok());
                            let bytes = bytes.map_or_default(size);
                            let look = ListRow::new().selected(self.table.as_ref() == Some(&table));
                            let (rect, response) = look.show(ui, name);
                            let at = pos2(rect.right() - theme::row::PADDING, rect.center().y);
                            let font = FontId::proportional(text::SMALL);
                            let end = ui.painter().text(
                                at,
                                Align2::RIGHT_CENTER,
                                bytes,
                                font,
                                pal().muted,
                            );
                            let left = rect.left() + theme::row::PADDING;
                            let font = FontId::proportional(text::BODY);
                            let room = (left, end.left() - left - theme::row::PADDING);
                            text_cell(ui, rect, room, (name, font, look.ink()));
                            if response.clicked() {
                                action = Some(Action::Table(table));
                            }
                        }
                    });
                }
            });
        action
    }

    pub(super) fn content(&mut self, ui: &mut Ui) -> Option<Action> {
        let source = self.source.as_ref()?;
        let read_only = source.read_only;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&source.name).strong());
            if let Some(table) = &self.table {
                ui.label(format!("› {}", table.display()));
            }
            let (label, tone) = if read_only {
                ("Read-only", Tone::Warning)
            } else {
                ("Read & write", Tone::Success)
            };
            ui.add(Badge::new(label, tone));
            if self.job.is_some() {
                ui.spinner();
            }
        });
        if !self.message.is_empty() {
            Message::info(&self.message).show(ui);
        }
        if self.sql_files {
            return self.console_ui(ui);
        }
        if self.table.is_none() {
            ui.label("Select a table or view to inspect it.");
            return None;
        }
        let strip = TabStrip::new(
            "MySQL table",
            [
                (Tab::Data, "Data"),
                (Tab::Columns, "Structure"),
                (Tab::Indexes, "Indexes"),
                (Tab::Relations, "Relations & constraints"),
                (Tab::Ddl, "DDL"),
            ],
        )
        .show(ui, &mut self.tab);
        if button(ui, "SQL console") {
            self.sql_files = true;
        }
        tabs::panel(ui, strip.selected, |ui| match self.tab {
            Tab::Data => self.data_ui(ui, read_only),
            Tab::Columns => {
                if let Some(table) = &self.columns {
                    metadata(ui, "mysql-columns", table);
                }
                None
            }
            Tab::Indexes => {
                self.index_ui(ui, read_only);
                None
            }
            Tab::Relations => {
                if let Some(relations) = &self.relations {
                    ui.strong("Foreign keys");
                    metadata(ui, "mysql-relations", relations);
                }
                if let Some(checks) = &self.checks {
                    ui.strong("CHECK constraints");
                    metadata(ui, "mysql-checks", checks);
                }
                None
            }
            Tab::Ddl => {
                if button(ui, "Copy DDL") {
                    ui.ctx().copy_text(self.ddl.clone());
                }
                ScrollArea::both().show(ui, |ui| {
                    ui.monospace(&self.ddl);
                });
                None
            }
        })
    }

    fn console_ui(&mut self, ui: &mut Ui) -> Option<Action> {
        ui.heading("SQL console");
        ui.add(
            TextField::new(&mut self.console)
                .code()
                .rows(5)
                .hint("SELECT …"),
        );
        let mut action = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.job.is_none(),
                    ActionButton::secondary("Run SQL").toolbar(),
                )
                .clicked()
            {
                action = Some(Action::Run);
            }
            if button(ui, "New SQL file") {
                action = Some(Action::NewFile);
            }
            if !self.console.trim().is_empty() && button(ui, "Add to agent…") {
                self.modal = Some(Modal::Agent {
                    structure: false,
                    selection: false,
                    sql: true,
                });
            }
        });
        SectionHeader::new("History").fold(ui, "mysql-query-history", false, |ui| {
            ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                for sql in self.history.iter().rev() {
                    let line = sql.lines().next().unwrap_or_default();
                    if ui.add(ActionButton::quiet(line).row()).clicked() {
                        self.console.clone_from(sql);
                    }
                }
            });
        });
        action
    }

    fn data_ui(&mut self, ui: &mut Ui, read_only: bool) -> Option<Action> {
        let idle = self.job.is_none();
        let can_reload = idle && self.changes.is_empty();
        if self.data.is_none() {
            return (idle && button(ui, "Retry table load")).then_some(Action::Load);
        }
        let mut action = self.data_toolbar(ui, can_reload);
        if !self.changes.is_empty() {
            ui.horizontal(|ui| {
                ui.label(format!("{} pending changes", self.changes.len()));
                if idle && button(ui, "Discard") {
                    self.changes.clear();
                }
                if idle && !read_only && button(ui, "Review changes") {
                    self.modal = Some(Modal::Review);
                }
            });
        }
        let editable = idle && !read_only && self.editable_table();
        if read_only {
            ui.label("Editing is disabled for this connection.");
        } else if !self.editable_table() {
            ui.label("Editing requires an InnoDB table with an editable primary-key identity.");
        }
        let click = self.draw_data(ui, can_reload, editable);
        match click {
            Some(GridAction::Sort(column)) => {
                let descending = self.sort == Some((column, false));
                self.sort = Some((column, descending));
                self.page = 0;
                action = Some(Action::Load);
            }
            Some(GridAction::Select(row, column, extend)) => {
                let anchor = self
                    .selection
                    .filter(|_| extend)
                    .map_or((row, column), |(anchor, _)| anchor);
                self.selection = Some((anchor, (row, column)));
            }
            Some(GridAction::Edit(row, column, set_null)) => {
                if let Some(cell) = self.cell_change(row, column) {
                    let is_null = set_null || cell.value.is_none();
                    self.modal = Some(Modal::Edit(cell, is_null));
                }
            }
            Some(GridAction::Copy(row, column)) => {
                if !self.contains_cell(row, column) {
                    self.selection = Some(((row, column), (row, column)));
                }
                self.modal = Some(Modal::Copy(self.copy.clone(), None));
            }
            None => {}
        }
        action
    }

    fn data_toolbar(&mut self, ui: &mut Ui, can_reload: bool) -> Option<Action> {
        let data = self.data.as_ref()?;
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(can_reload, |ui| {
                ui.label(RichText::new("WHERE").monospace());
                crate::drop_down::DropDown::new("Filter column", data.columns.iter().enumerate())
                    .width(110.0)
                    .show(ui, &mut self.filter_column);
                ui.label("=");
                ui.add(
                    TextField::new(&mut self.filter)
                        .toolbar()
                        .width(control::ROW * 4.0)
                        .hint("Value"),
                );
                if button(ui, "Apply filter") {
                    self.applied_filter.clone_from(&self.filter);
                    self.page = 0;
                    action = Some(Action::Load);
                }
                if button(ui, "Refresh") {
                    action = Some(Action::Load);
                }
                if self.page > 0 && button(ui, "Previous") {
                    self.page -= 1;
                    action = Some(Action::Load);
                }
                if data.rows.len() > PAGE && button(ui, "Next") {
                    self.page += 1;
                    action = Some(Action::Load);
                }
            });
            if self.selection.is_some() && button(ui, "Copy…") {
                self.modal = Some(Modal::Copy(self.copy.clone(), None));
            }
            if button(ui, "Add to agent…") {
                self.modal = Some(Modal::Agent {
                    structure: self.selection.is_none(),
                    selection: self.selection.is_some(),
                    sql: false,
                });
            }
            if button(ui, "Export page CSV") {
                action = Some(Action::Export);
            }
        });
        ui.label(format!(
            "Page {} · {} rows · {} ms",
            self.page + 1,
            data.rows.len().min(PAGE),
            self.elapsed.as_millis()
        ));
        if data.truncated {
            ui.label("Page truncated at the response limit.");
        }
        action
    }

    fn editable_table(&self) -> bool {
        let Some(table) = self.table.as_ref() else {
            return false;
        };
        let innodb = self.objects.as_ref().is_some_and(|objects| {
            objects.rows.iter().any(|row| {
                field(row, 0) == table.schema.as_deref()
                    && field(row, 1) == Some(&table.name)
                    && field(row, 4) == Some("InnoDB")
            })
        });
        let key = self.primary_key();
        innodb && !key.is_empty() && key.into_iter().all(|name| self.text_column(name))
    }

    fn text_column(&self, name: &str) -> bool {
        let info = self
            .columns
            .as_ref()
            .and_then(|columns| columns.rows.iter().find(|row| field(row, 0) == Some(name)));
        info.is_some_and(|row| {
            let ty = field(row, 1).unwrap_or_default();
            ![
                "blob",
                "binary",
                "bit",
                "geometry",
                "point",
                "polygon",
                "linestring",
            ]
            .iter()
            .any(|kind| ty.contains(kind))
        })
    }

    fn cell_change(&self, row: usize, column: usize) -> Option<CellChange> {
        let table = self.data.as_ref()?;
        let record = table.rows.get(row)?;
        let name = table.columns.get(column)?;
        let keys = self.primary_key();
        let generated = self.columns.as_ref()?.rows.iter().any(|row| {
            field(row, 0) == Some(name)
                && field(row, 5).is_some_and(|extra| {
                    extra.contains("VIRTUAL GENERATED") || extra.contains("STORED GENERATED")
                })
        });
        if keys.contains(&name.as_str()) || generated || !self.text_column(name) {
            return None;
        }
        let key: Vec<_> = keys
            .into_iter()
            .map(|key| {
                let index = table.columns.iter().position(|name| name == key)?;
                Some((key.into(), field(record, index)?.to_owned()))
            })
            .collect::<Option<_>>()?;
        if let Some(change) = self
            .changes
            .iter()
            .find(|change| change.key == key && change.column == *name)
        {
            return Some(change.clone());
        }
        let original = record.get(column)?.clone();
        Some(CellChange {
            key,
            column: name.clone(),
            value: original.clone(),
            original,
        })
    }

    pub(super) fn selected_cells(&self) -> (Vec<String>, Vec<Vec<Option<String>>>) {
        let (Some(data), Some(((a, b), (c, d)))) = (&self.data, self.selection) else {
            return (Vec::new(), Vec::new());
        };
        let columns = b.min(d)..=b.max(d);
        let names = columns
            .clone()
            .filter_map(|column| data.columns.get(column).cloned())
            .collect();
        let rows = (a.min(c)..=a.max(c))
            .map(|row| {
                columns
                    .clone()
                    .map(|column| self.display_cell(data, row, column))
                    .collect()
            })
            .collect();
        (names, rows)
    }

    fn display_cell(&self, data: &MysqlResult, row: usize, column: usize) -> Option<String> {
        if !self.changes.is_empty()
            && let Some(change) = self.cell_change(row, column)
        {
            return change.value;
        }
        value(data, row, column).map(str::to_owned)
    }

    pub(super) fn accept_current(&mut self, cell: usize, current: Option<String>) {
        if cell >= self.changes.len() {
            return;
        }
        let change = self.changes.remove(cell);
        let location = self.data.as_ref().and_then(|data| {
            let column = data
                .columns
                .iter()
                .position(|name| name == &change.column)?;
            let row = (0..data.rows.len().min(PAGE)).find(|row| {
                self.cell_change(*row, column)
                    .is_some_and(|cell| cell.key == change.key)
            })?;
            Some((row, column))
        });
        if let (Some((row, column)), Some(data)) = (location, &mut self.data) {
            data.rows[row][column] = current;
        }
    }

    fn contains_cell(&self, row: usize, column: usize) -> bool {
        self.selection.is_some_and(|((a, b), (c, d))| {
            (a.min(c)..=a.max(c)).contains(&row) && (b.min(d)..=b.max(d)).contains(&column)
        })
    }

    fn draw_data(&self, ui: &mut Ui, can_reload: bool, editable: bool) -> Option<GridAction> {
        let data = self.data.as_ref()?;
        let mut action = None;
        grid(
            ui,
            "mysql-data",
            data,
            data.rows.len().min(PAGE),
            |ui, row, col| {
                if let Some(row) = row {
                    let selection = self.contains_cell(row, col);
                    let value = self.display_cell(data, row, col);
                    let label = RichText::new(value.as_deref().unwrap_or("NULL")).monospace();
                    let response = grid_cell(ui, selection, label);
                    crate::button::focus_ring(ui, &response, crate::theme::radius::SMALL);
                    if editable && response.double_clicked() {
                        action = Some(GridAction::Edit(row, col, false));
                    } else if response.clicked() {
                        action = Some(GridAction::Select(
                            row,
                            col,
                            ui.input(|input| input.modifiers.shift),
                        ));
                    }
                    menu::context(&response).show(|ui| {
                        if Item::new("Copy…").icon(MenuIcon::Copy).chosen(ui) {
                            action = Some(GridAction::Copy(row, col));
                        }
                        if editable && self.cell_change(row, col).is_some() {
                            if Item::new("Edit cell").icon(MenuIcon::Pencil).chosen(ui) {
                                action = Some(GridAction::Edit(row, col, false));
                            }
                            if Item::new("Set NULL").chosen(ui) {
                                action = Some(GridAction::Edit(row, col, true));
                            }
                        }
                    });
                } else {
                    let name = &data.columns[col];
                    let label = match self.sort.filter(|(column, _)| *column == col) {
                        Some((_, true)) => format!("{name} ↓"),
                        Some((_, false)) => format!("{name} ↑"),
                        None => name.clone(),
                    };
                    if ui
                        .add_enabled(can_reload, ActionButton::quiet(label).row())
                        .clicked()
                    {
                        action = Some(GridAction::Sort(col));
                    }
                }
            },
        );
        action
    }

    fn index_ui(&mut self, ui: &mut Ui, read_only: bool) {
        let Some(indexes) = &self.indexes else {
            return;
        };
        let active = !read_only && self.job.is_none() && self.changes.is_empty();
        if ui
            .add_enabled(active, ActionButton::secondary("New index").toolbar())
            .clicked()
        {
            self.modal = Some(Modal::Index(IndexDraft::default()));
        }
        metadata(ui, "mysql-indexes", indexes);
        let mut names = std::collections::BTreeSet::new();
        for row in &indexes.rows {
            let Some(name) = field(row, 0).filter(|name| *name != "PRIMARY") else {
                continue;
            };
            if !names.insert(name) {
                continue;
            }
            let matching: Vec<_> = indexes
                .rows
                .iter()
                .filter(|row| field(row, 0) == Some(name))
                .collect();
            let simple = matching.iter().all(|row| {
                field(row, 3).is_some() && field(row, 5) == Some("BTREE") && field(row, 6).is_none()
            });
            ui.horizontal(|ui| {
                ui.label(name);
                if ui
                    .add_enabled(active && simple, ActionButton::secondary("Edit").toolbar())
                    .clicked()
                {
                    let columns = matching
                        .iter()
                        .filter_map(|row| Some((field(row, 3)?.into(), field(row, 4) == Some("D"))))
                        .collect();
                    self.modal = Some(Modal::Index(IndexDraft {
                        name: name.into(),
                        original: Some(name.into()),
                        unique: field(row, 1) == Some("YES"),
                        columns,
                    }));
                }
                if ui
                    .add_enabled(active, ActionButton::danger_outlined("Drop").row())
                    .clicked()
                {
                    self.modal = Some(Modal::DropIndex(name.into()));
                }
            });
        }
    }
}

enum GridAction {
    Select(usize, usize, bool),
    Edit(usize, usize, bool),
    Copy(usize, usize),
    Sort(usize),
}

pub(super) fn metadata(ui: &mut Ui, id: &str, table: &MysqlResult) {
    if table.rows.is_empty() {
        ui.label("No entries");
    }
    if table.truncated {
        ui.label("Result truncated.");
    }
    grid(ui, id, table, table.rows.len(), |ui, row, col| {
        if let Some(row) = row {
            ui.add(
                egui::Label::new(
                    RichText::new(value(table, row, col).unwrap_or("NULL")).monospace(),
                )
                .truncate(),
            );
        } else {
            ui.strong(table.columns[col].replace('_', " "));
        }
    });
}

fn grid(
    ui: &mut Ui,
    id: &str,
    table: &MysqlResult,
    count: usize,
    mut cell: impl FnMut(&mut Ui, Option<usize>, usize),
) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
            let mut builder = TableBuilder::new(ui)
                .id_salt(id)
                .striped(true)
                .resizable(true)
                .max_scroll_height(320.0)
                .min_scrolled_height(0.0);
            for _ in &table.columns {
                builder = builder.column(Column::initial(142.0).at_least(55.0).clip(true));
            }
            builder
                .header(24.0, |mut head| {
                    for col in 0..table.columns.len() {
                        head.col(|ui| cell(ui, None, col));
                    }
                })
                .body(|body| {
                    body.rows(row::DENSE, count, |mut row| {
                        let i = row.index();
                        for col in 0..table.columns.len() {
                            row.col(|ui| cell(ui, Some(i), col));
                        }
                    });
                });
        });
    });
}

#[expect(
    clippy::cast_precision_loss,
    reason = "The size is displayed as an approximation"
)]
fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
