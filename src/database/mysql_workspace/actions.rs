use super::{
    App, CellChange, Context, Job, Kind, MysqlOperation, MysqlWorkspace, PAGE, Source, Tab,
    TableName, Target, Ui, View, field, identifier, invoke, literal, objects_sql, password,
};
use crate::{Attachment, button::ActionButton, checkbox::Checkbox, dialog, text_field::TextField};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

pub(super) enum Action {
    Source(Source),
    Objects,
    Table(TableName),
    Load,
    EditSource,
    NewFile,
    OpenFile(PathBuf),
    Run,
    Export,
}

pub(super) enum Modal {
    Source,
    Edit(CellChange, bool),
    Review,
    Conflict(usize, Option<String>),
    Copy(CopyOptions, Option<CopySelection>),
    Agent {
        structure: bool,
        selection: bool,
        sql: bool,
    },
    Index(IndexDraft),
    DropIndex(String),
}

#[derive(Clone, Default)]
pub(super) struct IndexDraft {
    pub name: String,
    pub original: Option<String>,
    pub unique: bool,
    pub columns: Vec<(String, bool)>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
enum Format {
    #[default]
    List,
    Csv,
    Tsv,
    Json,
    SqlIn,
}

pub(super) struct CopySelection {
    pub columns: Vec<String>,
    pub rows: Vec<super::super::Row>,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(super) struct CopyOptions {
    format: Format,
    separator: String,
    null: String,
    headers: bool,
    quotes: bool,
    remember: bool,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            format: Format::List,
            separator: ", ".into(),
            null: "NULL".into(),
            headers: false,
            quotes: false,
            remember: false,
        }
    }
}

enum Apply {
    Cancel,
    Test,
    Source,
    Edit,
    Save,
    Current,
    Overwrite,
    Copy(String),
    Agent(String),
    Index(String),
}

impl App {
    pub(super) fn mysql_action(&mut self, action: Action, ctx: &Context) {
        let view = &mut self.db.mysql;
        let Some(source) = view.source.clone() else {
            return;
        };
        match action {
            Action::Source(source) => self.open_mysql_workspace(&source, ctx),
            Action::Objects => self.mysql_request(
                &source,
                Target::Objects,
                MysqlOperation::Read(vec![objects_sql()]),
                ctx,
            ),
            Action::Table(table) => {
                view.table = Some(table);
                view.page = 0;
                view.sort = None;
                view.filter.clear();
                view.applied_filter.clear();
                view.filter_column = 0;
                view.data = None;
                view.columns = None;
                view.indexes = None;
                view.relations = None;
                view.checks = None;
                view.ddl.clear();
                view.tab = Tab::Data;
                self.mysql_load_table(true, ctx);
            }
            Action::Load => self.mysql_load_table(self.db.mysql.columns.is_none(), ctx),
            Action::EditSource => {
                self.db.draft = source;
                self.db.secret.clear();
                view.modal = Some(Modal::Source);
            }
            Action::NewFile => self.new_sql_file(),
            Action::OpenFile(path) => self.open_tab(&path),
            Action::Run => {
                let sql = view.console.trim().to_owned();
                if sql.is_empty() {
                    return;
                }
                view.console_has_run = true;
                view.history.push(sql.clone());
                if view.history.len() > 100 {
                    view.history.remove(0);
                }
                if source.read_only {
                    self.mysql_console_read(&source, sql, ctx);
                } else {
                    self.start_query(
                        &source,
                        &sql,
                        super::super::Purpose::Query(source.name.clone()),
                        ctx,
                    );
                }
            }
            Action::Export => self.mysql_export(),
        }
    }

    pub(super) fn mysql_modal(&mut self, ctx: &Context) {
        let Some(mut modal) = self.db.mysql.modal.take() else {
            return;
        };
        let apply = dialog::Surface::new("mysql-workspace-dialog", 570.0).show(
            ctx,
            Apply::Cancel,
            |ui, _| {
                if matches!(modal, Modal::Source) {
                    ui.heading("Edit MySQL source");
                    self.db.source_form(ui);
                    ui.add(Checkbox::new(&mut self.db.draft.read_only, "Read-only"));
                    ui.label(&self.db.mysql.message);
                    return ui
                        .horizontal(|ui| {
                            let test = button(ui, "Test connection");
                            let save = button(ui, "Save");
                            if test {
                                Some(Apply::Test)
                            } else if save {
                                Some(Apply::Source)
                            } else {
                                cancel(ui)
                            }
                        })
                        .inner;
                }
                modal.draw(ui, &self.db.mysql)
            },
        );
        if let Some(apply) = apply {
            self.apply_mysql_modal(ctx, modal, apply);
        } else {
            self.db.mysql.modal = Some(modal);
        }
    }

    fn apply_mysql_modal(&mut self, ctx: &Context, modal: Modal, apply: Apply) {
        match (modal, apply) {
            (Modal::Source, Apply::Test) => {
                self.db.mysql.modal = Some(Modal::Source);
                self.mysql_test(ctx);
            }
            (Modal::Source, Apply::Source) if self.db.draft.kind == Kind::Mysql => {
                let source = self.db.draft.clone();
                self.save_source(false);
                if self
                    .selected_source_ref()
                    .is_some_and(|saved| *saved == source)
                {
                    self.open_mysql_workspace(&source, ctx);
                } else {
                    self.db.mysql.message.clone_from(&self.db.message);
                    self.db.mysql.modal = Some(Modal::Source);
                }
            }
            (Modal::Edit(mut cell, null), Apply::Edit) => {
                if null {
                    cell.value = None;
                }
                let changes = &mut self.db.mysql.changes;
                changes.retain(|other| other.key != cell.key || other.column != cell.column);
                if cell.original != cell.value {
                    changes.push(cell);
                }
            }
            (Modal::Conflict(cell, current), Apply::Current) => {
                self.db.mysql.accept_current(cell, current);
            }
            (Modal::Conflict(cell, current), Apply::Overwrite) => {
                if let Some(change) = self.db.mysql.changes.get_mut(cell) {
                    change.original = current;
                }
                self.mysql_save(ctx);
            }
            (Modal::Review, Apply::Save) => self.mysql_save(ctx),
            (Modal::Copy(options, _), Apply::Copy(text)) => {
                if options.remember {
                    self.mysql_save_copy_options(&options);
                }
                self.db.mysql.copy = options;
                ctx.copy_text(text);
            }
            (Modal::Agent { .. }, Apply::Agent(text)) => self.mysql_attach(text),
            (_, Apply::Index(sql)) => {
                if let Some(source) = self
                    .db
                    .mysql
                    .source
                    .clone()
                    .filter(|source| !source.read_only)
                {
                    self.mysql_request(&source, Target::Index, MysqlOperation::Statement(sql), ctx);
                }
            }
            _ => {}
        }
    }

    fn mysql_save(&mut self, ctx: &Context) {
        let view = &self.db.mysql;
        let (Some(source), Some(table)) = (
            view.source.clone().filter(|source| !source.read_only),
            &view.table,
        ) else {
            return;
        };
        let Some(schema) = table.schema.clone() else {
            return;
        };
        let operation = MysqlOperation::Edit {
            schema,
            table: table.name.clone(),
            cells: view.changes.clone(),
        };
        self.mysql_request(&source, Target::Save, operation, ctx);
    }

    fn mysql_test(&mut self, ctx: &Context) {
        if self.db.mysql.job.is_some() || self.db.draft.kind != Kind::Mysql {
            return;
        }
        let source = self.db.draft.clone();
        let secret = (!self.db.secret.is_empty()).then(|| self.db.secret.clone());
        let Some(root) = self
            .workspace
            .as_ref()
            .map(|project| project.root().to_path_buf())
        else {
            return;
        };
        let env = self.environment.clone();
        let client = self.db.engine_host(Kind::Mysql).client();
        let (sender, result) = mpsc::channel();
        self.db.mysql.job = Some(Job {
            key: format!("{env}/{}", source.name),
            result,
            target: Target::Test,
            start: Instant::now(),
        });
        self.db.mysql.message = "Testing connection…".into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let password = secret.or_else(|| password(&root, &env, &source.name));
            let operation = MysqlOperation::Read(vec!["SELECT VERSION()".into()]);
            let _ = sender.send(invoke(
                &client,
                &MysqlWorkspace {
                    source,
                    password,
                    operation,
                },
            ));
            ctx.request_repaint();
        });
    }

    fn mysql_save_copy_options(&mut self, options: &CopyOptions) {
        let Some(project) = &self.workspace else {
            return;
        };
        let path = project.root().join(".neruvik/mysql-copy.json");
        if let Err(error) = crate::workspace::write_json(&path, options) {
            self.db.mysql.message = error.to_string();
        }
    }

    fn mysql_attach(&mut self, text: String) {
        let view = &self.db.mysql;
        let label = view.table.as_ref().map_or_else(
            || {
                view.source
                    .as_ref()
                    .map_or_default(|source| source.name.clone())
            },
            TableName::display,
        );
        let last_line = text.lines().count().max(1);
        self.attachment = Some(Attachment {
            path: PathBuf::from(label),
            text,
            first_line: 1,
            last_line,
            database: true,
        });
        self.panels.show(crate::tool_windows::Panel::Agent);
        self.agent_activity = false;
    }

    fn mysql_export(&mut self) {
        let Some(table) = self.db.mysql.data.as_ref() else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("mysql-page.csv")
            .add_filter("CSV", &["csv"])
            .save_file()
        else {
            return;
        };
        let result =
            super::super::csv::Export::create(&path, &table.columns).and_then(|mut export| {
                export.rows(&table.rows[..table.rows.len().min(PAGE)])?;
                export.finish(&super::super::csv::Fate::default())
            });
        self.db.mysql.message = match result {
            Ok(rows) => format!("Exported {rows} rows."),
            Err(error) => error,
        };
    }
}

impl Modal {
    fn draw(&mut self, ui: &mut Ui, view: &View) -> Option<Apply> {
        match self {
            Self::Source => None,
            Self::Edit(cell, null) => {
                ui.heading(format!("Edit {}", cell.column));
                ui.add_enabled_ui(!*null, |ui| {
                    ui.add(TextField::new(cell.value.get_or_insert_with(String::new)));
                });
                ui.add(Checkbox::new(null, "Set NULL"));
                if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    return Some(Apply::Edit);
                }
                confirm(ui, "Apply locally", Apply::Edit)
            }
            Self::Review => {
                ui.heading("Review changes");
                let table = view.table.as_ref()?;
                egui::ScrollArea::vertical()
                    .max_height(330.0)
                    .show(ui, |ui| {
                        for cell in &view.changes {
                            ui.label(format!(
                                "{} · {} → {}",
                                cell.column,
                                display(cell.original.as_deref()),
                                display(cell.value.as_deref())
                            ));
                            let key = cell
                                .key
                                .iter()
                                .map(|(name, value)| {
                                    format!("{} = {}", identifier(name), literal(value))
                                })
                                .collect::<Vec<_>>()
                                .join(" AND ");
                            ui.monospace(format!(
                                "UPDATE {} SET {} = {} WHERE {key};",
                                table.quoted(Kind::Mysql),
                                identifier(&cell.column),
                                sql_value(cell.value.as_deref())
                            ));
                        }
                    });
                confirm(ui, "Save to database", Apply::Save)
            }
            Self::Conflict(index, current) => {
                let cell = view.changes.get(*index)?;
                ui.heading("Database value changed");
                ui.label(format!(
                    "Before editing · {}",
                    display(cell.original.as_deref())
                ));
                ui.label(format!("In the database · {}", display(current.as_deref())));
                ui.label(format!("Your change · {}", display(cell.value.as_deref())));
                ui.horizontal_wrapped(|ui| {
                    if button(ui, "Use database value") {
                        Some(Apply::Current)
                    } else if button(ui, "Save my value") {
                        Some(Apply::Overwrite)
                    } else {
                        cancel(ui)
                    }
                })
                .inner
            }
            Self::Copy(options, result) => options.draw(ui, view, result.as_ref()),
            Self::Agent {
                structure,
                selection,
                sql,
            } => agent_dialog(ui, view, structure, selection, sql),
            Self::Index(draft) => draft.draw(ui, view),
            Self::DropIndex(name) => {
                let table = view.table.as_ref()?.quoted(Kind::Mysql);
                ui.heading("Drop index");
                let statement = format!("ALTER TABLE {table} DROP INDEX {}", identifier(name));
                ui.monospace(&statement);
                confirm(ui, "Drop index", Apply::Index(statement))
            }
        }
    }
}

fn agent_dialog(
    ui: &mut Ui,
    view: &View,
    structure: &mut bool,
    selection: &mut bool,
    sql: &mut bool,
) -> Option<Apply> {
    ui.heading("Add context to agent");
    ui.add(Checkbox::new(structure, "Table structure"));
    ui.add(Checkbox::new(selection, "Selected values"));
    ui.add(Checkbox::new(sql, "SQL query"));
    let mut parts = Vec::new();
    if *structure {
        parts.push(view.ddl.clone());
    }
    if *selection {
        parts.push(view.copy.output(view));
    }
    if *sql {
        parts.push(if view.sql_files {
            view.console.clone()
        } else {
            view.table
                .as_ref()
                .map_or_else(String::new, |table| view.data_sql(table))
        });
    }
    let text: String = parts.join("\n\n").chars().take(12_000).collect();
    preview(ui, &text);
    if text.trim().is_empty() {
        cancel(ui)
    } else {
        confirm(ui, "Add to conversation", Apply::Agent(text))
    }
}

impl IndexDraft {
    fn draw(&mut self, ui: &mut Ui, view: &View) -> Option<Apply> {
        ui.heading(if self.original.is_some() {
            "Edit index"
        } else {
            "New index"
        });
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(TextField::new(&mut self.name));
        });
        ui.add(Checkbox::new(&mut self.unique, "UNIQUE"));
        ui.label("Method · BTREE");
        let columns = view.columns.as_ref()?;
        let mut move_column = None;
        let mut remove = None;
        let len = self.columns.len();
        for (index, (name, descending)) in self.columns.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                crate::drop_down::DropDown::new(
                    format!("Column {}", index + 1),
                    columns
                        .rows
                        .iter()
                        .filter_map(|row| field(row, 0))
                        .map(|name| (name.to_owned(), name)),
                )
                .width(145.0)
                .show(ui, name);
                ui.add(Checkbox::new(descending, "DESC"));
                if index > 0 && button(ui, "↑") {
                    move_column = Some((index, index - 1));
                }
                if index + 1 < len && button(ui, "↓") {
                    move_column = Some((index, index + 1));
                }
                if button(ui, "Remove") {
                    remove = Some(index);
                }
            });
        }
        if let Some((a, b)) = move_column {
            self.columns.swap(a, b);
        }
        if let Some(index) = remove {
            self.columns.remove(index);
        }
        if button(ui, "Add column")
            && let Some(name) = columns
                .rows
                .iter()
                .filter_map(|row| field(row, 0))
                .find(|name| !self.columns.iter().any(|(used, _)| used == name))
        {
            self.columns.push((name.into(), false));
        }
        let statement = self.statement(view.table.as_ref()?);
        if let Some(sql) = statement {
            preview(ui, &sql);
            confirm(ui, "Save index", Apply::Index(sql))
        } else {
            ui.label("Enter a name and choose distinct columns.");
            cancel(ui)
        }
    }

    fn statement(&self, table: &TableName) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("PRIMARY")
            || self.columns.is_empty()
            || self
                .columns
                .iter()
                .enumerate()
                .any(|(i, (name, _))| self.columns[..i].iter().any(|(used, _)| name == used))
        {
            return None;
        }
        let drop = self.original.as_ref().map_or_else(String::new, |name| {
            format!("DROP INDEX {}, ", identifier(name))
        });
        let unique = if self.unique { "UNIQUE " } else { "" };
        let columns = self
            .columns
            .iter()
            .map(|(name, desc)| {
                format!(
                    "{} {}",
                    identifier(name),
                    if *desc { "DESC" } else { "ASC" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "ALTER TABLE {} {drop}ADD {unique}INDEX {} USING BTREE ({columns})",
            table.quoted(Kind::Mysql),
            identifier(name)
        ))
    }
}

impl CopyOptions {
    fn draw(&mut self, ui: &mut Ui, view: &View, result: Option<&CopySelection>) -> Option<Apply> {
        ui.heading("Copy selection");
        crate::drop_down::DropDown::new(
            "Copy format",
            [
                (Format::List, "List"),
                (Format::Csv, "CSV"),
                (Format::Tsv, "TSV"),
                (Format::Json, "JSON"),
                (Format::SqlIn, "SQL IN"),
            ],
        )
        .show(ui, &mut self.format);
        if self.format == Format::List {
            ui.horizontal(|ui| {
                ui.label("Separator");
                ui.add(TextField::new(&mut self.separator));
            });
            ui.horizontal(|ui| {
                ui.label("NULL text");
                ui.add(TextField::new(&mut self.null));
            });
            ui.add(Checkbox::new(&mut self.quotes, "Quote values"));
        }
        if matches!(self.format, Format::List | Format::Csv | Format::Tsv) {
            ui.add(Checkbox::new(&mut self.headers, "Include column names"));
        }
        let text = if let Some(result) = result {
            self.format_cells(&result.columns, &result.rows)
        } else {
            self.output(view)
        };
        preview(ui, &text);
        ui.add(Checkbox::new(&mut self.remember, "Remember copy settings"));
        confirm(ui, "Copy", Apply::Copy(text))
    }

    fn output(&self, view: &View) -> String {
        let (columns, rows) = view.selected_cells();
        self.format_cells(&columns, &rows)
    }

    fn format_cells(&self, columns: &[String], rows: &[super::super::Row]) -> String {
        let record = |row: &[Option<String>]| -> String {
            match self.format {
                Format::List => row
                    .iter()
                    .map(|value| match value {
                        Some(value) if self.quotes => quoted(value),
                        Some(value) => value.clone(),
                        None => self.null.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join(&self.separator),
                Format::Csv | Format::Tsv => {
                    let delimiter = if self.format == Format::Csv {
                        ","
                    } else {
                        "\t"
                    };
                    row.iter()
                        .map(|value| value.as_deref().map_or_else(String::new, quoted))
                        .collect::<Vec<_>>()
                        .join(delimiter)
                }
                Format::SqlIn => {
                    let value = row
                        .iter()
                        .map(|value| sql_value(value.as_deref()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    if row.len() > 1 {
                        format!("({value})")
                    } else {
                        value
                    }
                }
                Format::Json => String::new(),
            }
        };
        match self.format {
            Format::Json => serde_json::to_string_pretty(
                &rows
                    .iter()
                    .map(|row| {
                        columns
                            .iter()
                            .zip(row)
                            .collect::<std::collections::BTreeMap<_, _>>()
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap_or_default(),
            Format::SqlIn => format!(
                "IN ({})",
                rows.iter()
                    .map(|row| record(row))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            _ => {
                let mut lines: Vec<_> = rows.iter().map(|row| record(row)).collect();
                if self.headers {
                    lines.insert(
                        0,
                        record(&columns.iter().cloned().map(Some).collect::<Vec<_>>()),
                    );
                }
                lines.join("\n")
            }
        }
    }
}

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
fn display(value: Option<&str>) -> &str {
    value.unwrap_or("NULL")
}
fn sql_value(value: Option<&str>) -> String {
    value.map_or_else(|| "NULL".into(), literal)
}

pub(super) fn button(ui: &mut Ui, label: &str) -> bool {
    ui.add(ActionButton::secondary(label)).clicked()
}

fn cancel(ui: &mut Ui) -> Option<Apply> {
    button(ui, "Cancel").then_some(Apply::Cancel)
}

fn confirm(ui: &mut Ui, label: &str, action: Apply) -> Option<Apply> {
    let destructive = matches!(action, Apply::Index(_)) && label == "Drop index";
    dialog::footer(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut answer = None;
            for accept in dialog::from_right(ui.ctx(), [true, false]) {
                if accept {
                    let button = if destructive {
                        ActionButton::danger(label)
                    } else {
                        ActionButton::primary(label)
                    };
                    if ui.add(button).clicked() {
                        answer = Some(true);
                    }
                } else if cancel(ui).is_some() {
                    answer = Some(false);
                }
            }
            answer.map(|accept| if accept { action } else { Apply::Cancel })
        })
        .inner
    })
}

fn preview(ui: &mut Ui, text: &str) {
    egui::ScrollArea::vertical()
        .max_height(200.0)
        .show(ui, |ui| {
            ui.monospace(text);
        });
}
