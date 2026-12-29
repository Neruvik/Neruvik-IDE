use super::{App, Kind, Source, TableName, password, plugin, quote_identifier};
use crate::tools::Tool;
use egui::{Context, RichText, Ui};
use neruvik_database::protocol::{
    self, CellChange, MysqlOperation, MysqlReply, MysqlResult, MysqlWorkspace,
};
use neruvik_plugin_host::{Client, Effect};
use std::fmt::Write as _;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

mod actions;
mod widgets;

const PAGE: usize = 100;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Data,
    Columns,
    Indexes,
    Relations,
    Ddl,
}

#[derive(Clone, Copy)]
enum Target {
    Objects,
    Table,
    Page,
    Test,
    Save,
    Index,
    Console,
}

struct Job {
    key: String,
    target: Target,
    result: Receiver<Result<MysqlReply, String>>,
    start: Instant,
}

#[derive(Default)]
pub(super) struct View {
    source: Option<Source>,
    environment: String,
    objects: Option<MysqlResult>,
    search: String,
    table: Option<TableName>,
    data: Option<MysqlResult>,
    columns: Option<MysqlResult>,
    indexes: Option<MysqlResult>,
    relations: Option<MysqlResult>,
    checks: Option<MysqlResult>,
    ddl: String,
    tab: Tab,
    page: usize,
    sort: Option<(usize, bool)>,
    filter_column: usize,
    filter: String,
    applied_filter: String,
    job: Option<Job>,
    message: String,
    elapsed: Duration,
    selection: Option<((usize, usize), (usize, usize))>,
    modal: Option<actions::Modal>,
    changes: Vec<CellChange>,
    sql_files: bool,
    console: String,
    console_has_run: bool,
    history: Vec<String>,
    copy: actions::CopyOptions,
}

impl App {
    pub(crate) fn mysql_workspace_open(&self) -> bool {
        self.db.mysql.source.is_some()
    }

    pub(crate) fn close_mysql_workspace(&mut self) {
        if self.db.mysql.job.is_some() || !self.db.mysql.changes.is_empty() {
            self.db.mysql.message =
                "Finish the operation or discard pending changes before closing the MySQL tab."
                    .into();
            return;
        }
        self.db.mysql = View::default();
    }

    pub(super) fn open_mysql_workspace(&mut self, source: &Source, ctx: &Context) {
        if self.db.mysql.job.is_some() || !self.db.mysql.changes.is_empty() {
            self.show_tool(Tool::Mysql);
            return;
        }
        self.db.selected = Some(source.name.clone());
        let copy = self
            .workspace
            .as_ref()
            .and_then(|project| {
                let bytes = std::fs::read(project.root().join(".neruvik/mysql-copy.json")).ok()?;
                serde_json::from_slice(&bytes).ok()
            })
            .unwrap_or_default();
        self.db.mysql = View {
            copy,
            source: Some(source.clone()),
            environment: self.environment.clone(),
            ..View::default()
        };
        self.show_tool(Tool::Mysql);
        self.mysql_request(
            source,
            Target::Objects,
            MysqlOperation::Read(vec![objects_sql()]),
            ctx,
        );
    }

    fn mysql_request(
        &mut self,
        source: &Source,
        target: Target,
        operation: MysqlOperation,
        ctx: &Context,
    ) {
        if self.db.mysql.job.is_some()
            || self.db.engine_host(Kind::Mysql).status() == neruvik_plugin_host::Status::Disabled
        {
            return;
        }
        let Some(root) = self
            .workspace
            .as_ref()
            .map(|project| project.root().to_path_buf())
        else {
            return;
        };
        let source = source.clone();
        let environment = self.environment.clone();
        let client = self.db.engine_host(Kind::Mysql).client();
        let ctx = ctx.clone();
        let (sender, result) = mpsc::channel();
        self.db.mysql.message.clear();
        self.db.mysql.job = Some(Job {
            key: format!("{environment}/{}", source.name),
            result,
            target,
            start: Instant::now(),
        });
        std::thread::spawn(move || {
            let secret = password(&root, &environment, &source.name);
            let result = invoke(
                &client,
                &MysqlWorkspace {
                    source,
                    password: secret,
                    operation,
                },
            );
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    pub(crate) fn poll_mysql_workspace(&mut self, ctx: &Context) {
        if self.db.mysql.source.is_some() && self.db.mysql.environment != self.environment {
            self.db.mysql = View::default();
            return;
        }
        let Some(job) = &self.db.mysql.job else {
            return;
        };
        let reply = match job.result.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Disconnected) => {
                Err("MySQL worker disconnected. Check the server before retrying a write.".into())
            }
            Err(TryRecvError::Empty) => return,
        };
        let Some(job) = self.db.mysql.job.take() else {
            return;
        };
        let target = job.target;
        let elapsed = job.start.elapsed();
        if matches!(target, Target::Console) {
            self.mysql_console_result(&job.key, reply, elapsed);
            return;
        }
        let load_page =
            matches!(target, Target::Table) && matches!(reply, Ok(MysqlReply::Results(_)));
        let refresh = self.db.mysql.receive(target, reply, elapsed);
        if refresh || load_page {
            self.mysql_load_table(refresh, ctx);
        }
    }

    pub(super) fn mysql_console_read(&mut self, source: &Source, sql: String, ctx: &Context) {
        self.mysql_request(
            source,
            Target::Console,
            MysqlOperation::Read(vec![sql]),
            ctx,
        );
    }

    fn mysql_console_result(
        &mut self,
        key: &str,
        reply: Result<MysqlReply, String>,
        elapsed: Duration,
    ) {
        let result = match reply {
            Ok(MysqlReply::Results(tables)) => tables
                .into_iter()
                .next()
                .ok_or_else(|| "No result".to_owned()),
            Ok(_) => Err("Unexpected MySQL result.".into()),
            Err(error) => Err(error),
        };
        match result {
            Ok(result) => {
                if let Some(Ok(previous)) = &self.db.result
                    && previous.rest == super::Rest::Open
                {
                    self.db.stop(&previous.key);
                }
                let table = super::Table {
                    columns: result.columns,
                    rows: result.rows,
                };
                let mut output = super::Output::new(key, 0, table, super::Rest::Complete, elapsed);
                if result.truncated {
                    output.close(
                        Some("Result truncated at the read session limit.".into()),
                        false,
                    );
                }
                self.db.result = Some(Ok(output));
            }
            Err(error) => {
                self.db.mysql.message.clone_from(&error);
                self.db.show_error(error);
            }
        }
    }

    fn mysql_load_table(&mut self, structure: bool, ctx: &Context) {
        let view = &self.db.mysql;
        let (Some(source), Some(table)) = (view.source.clone(), &view.table) else {
            return;
        };
        let (target, queries) = if structure {
            let is_view = view.objects.as_ref().is_some_and(|objects| {
                objects.rows.iter().any(|row| {
                    field(row, 0) == table.schema.as_deref()
                        && field(row, 1) == Some(&table.name)
                        && field(row, 2) == Some("VIEW")
                })
            });
            (Target::Table, structure_sql(table, is_view))
        } else {
            (Target::Page, vec![view.data_sql(table)])
        };
        self.mysql_request(&source, target, MysqlOperation::Read(queries), ctx);
    }

    pub(crate) fn mysql_workspace_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let sources = self.database_sources();
        let files = self.workspace.as_ref().map_or_default(|project| {
            let mut files: Vec<_> = std::fs::read_dir(project.root().join(super::DIR))
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|file| file.path().extension().is_some_and(|ext| ext == "sql"))
                .map(|file| std::path::Path::new(super::DIR).join(file.file_name()))
                .collect();
            files.sort();
            files
        });
        let mut action = None;
        let mut content_action = None;
        let enabled = self.db.engine_enabled(Kind::Mysql);
        let view = &mut self.db.mysql;
        if !enabled {
            ui.label(t!(
                "database.error.engine_disabled",
                driver = Kind::Mysql.title()
            ));
            return;
        }
        let sidebar = (ui.available_width() * 0.24).clamp(150.0, 270.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(sidebar);
                ui.set_max_width(sidebar);
                action = view
                    .navigation(ui, &sources)
                    .or_else(|| view.files(ui, &files));
            });
            ui.separator();
            ui.vertical(|ui| {
                content_action = view.content(ui);
            });
        });
        let show_result = view.sql_files
            && view.console_has_run
            && view.source.as_ref().is_some_and(|source| {
                let key = format!("{}/{}", view.environment, source.name);
                self.db
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.key == key)
                    || self.db.result.as_ref().is_some_and(|result| {
                        result.as_ref().is_ok_and(|output| output.key == key) || result.is_err()
                    })
            });
        if show_result {
            if let Some(Ok(output)) = &self.db.result
                && !output.table.rows.is_empty()
                && actions::button(ui, "Copy first page…")
            {
                let selection = actions::CopySelection {
                    columns: output.table.columns.clone(),
                    rows: output.table.rows.iter().take(PAGE).cloned().collect(),
                };
                self.db.mysql.modal = Some(actions::Modal::Copy(
                    self.db.mysql.copy.clone(),
                    Some(selection),
                ));
            }
            self.sql_view(ui);
        }
        if let Some(action) = content_action.or(action) {
            self.mysql_action(action, ctx);
        }
        self.mysql_modal(ctx);
    }
}

fn invoke(client: &Client, request: &MysqlWorkspace) -> Result<MysqlReply, String> {
    let effect = if matches!(request.operation, MysqlOperation::Read(_)) {
        Effect::ReadOnly
    } else {
        Effect::MayWrite
    };
    client
        .invoke(
            protocol::MYSQL_WORKSPACE,
            request,
            neruvik_plugin_host::RequestOptions {
                locale: &rust_i18n::locale(),
                effect,
                timeout: Duration::from_secs(60),
            },
        )
        .map_err(|error| match error {
            neruvik_plugin_host::Error::Backend(message)
                if message == "Unknown database method" =>
            {
                "Update the MySQL engine to use the database workspace.".into()
            }
            error => plugin::plugin_error(error),
        })
}

impl View {
    fn receive(
        &mut self,
        target: Target,
        reply: Result<MysqlReply, String>,
        elapsed: Duration,
    ) -> bool {
        match reply {
            Ok(MysqlReply::Results(results)) => self.receive_results(target, results, elapsed),
            Ok(MysqlReply::Conflict { cell, current }) => {
                self.modal = Some(actions::Modal::Conflict(cell, current));
                false
            }
            Ok(MysqlReply::MissingRow) => {
                self.message = "A row was deleted or its primary key changed. Discard or revise the pending changes.".into();
                false
            }
            Err(error) => {
                self.message = error;
                false
            }
        }
    }

    fn receive_results(
        &mut self,
        target: Target,
        results: Vec<MysqlResult>,
        elapsed: Duration,
    ) -> bool {
        let mut results = results.into_iter();
        match target {
            Target::Objects => self.objects = results.next(),
            Target::Page => {
                self.data = results.next();
                self.selection = None;
                self.elapsed = elapsed;
            }
            Target::Table => {
                self.columns = results.next();
                self.indexes = results.next().map(index_details);
                self.relations = results.next();
                self.checks = results.next();
                self.ddl = results
                    .next()
                    .and_then(|table| table.rows.into_iter().next())
                    .and_then(|row| row.into_iter().nth(1).flatten())
                    .unwrap_or_default();
            }
            Target::Test => {
                self.message = format!(
                    "Connected to MySQL {}",
                    results
                        .next()
                        .as_ref()
                        .and_then(|result| value(result, 0, 0))
                        .unwrap_or_default()
                );
            }
            Target::Save | Target::Index => {
                self.changes.clear();
                self.message = "Changes saved.".into();
                return true;
            }
            Target::Console => {}
        }
        false
    }

    fn data_sql(&self, table: &TableName) -> String {
        let mut sql = format!("SELECT * FROM {}", table.quoted(Kind::Mysql));
        if let Some(column) = self
            .column_name(self.filter_column)
            .filter(|_| !self.applied_filter.is_empty())
        {
            let _ = write!(
                sql,
                " WHERE {} = {}",
                identifier(column),
                literal(&self.applied_filter)
            );
        }
        let mut order = Vec::new();
        if let Some((column, desc)) = self
            .sort
            .and_then(|(i, desc)| Some((self.column_name(i)?, desc)))
        {
            order.push(format!(
                "{} {}",
                identifier(column),
                if desc { "DESC" } else { "ASC" }
            ));
        }
        order.extend(self.primary_key().into_iter().map(identifier));
        if !order.is_empty() {
            let _ = write!(sql, " ORDER BY {}", order.join(", "));
        }
        let _ = write!(
            sql,
            " LIMIT {} OFFSET {}",
            PAGE + 1,
            self.page.saturating_mul(PAGE)
        );
        sql
    }

    fn column_name(&self, column: usize) -> Option<&str> {
        self.data.as_ref()?.columns.get(column).map(String::as_str)
    }

    fn primary_key(&self) -> Vec<&str> {
        self.indexes
            .as_ref()
            .into_iter()
            .flat_map(|table| &table.rows)
            .filter(|row| field(row, 0) == Some("PRIMARY"))
            .filter_map(|row| field(row, 3))
            .collect()
    }
}

fn field(row: &[Option<String>], column: usize) -> Option<&str> {
    row.get(column)?.as_deref()
}

fn value(table: &MysqlResult, row: usize, column: usize) -> Option<&str> {
    field(table.rows.get(row)?, column)
}

fn identifier(value: &str) -> String {
    quote_identifier(value, Kind::Mysql)
}

fn literal(value: &str) -> String {
    let mut hex = String::new();
    for byte in value.bytes() {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("CONVERT(X'{hex}' USING utf8mb4)")
}

fn objects_sql() -> String {
    "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, DATA_LENGTH + INDEX_LENGTH AS Bytes, ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE IN ('BASE TABLE', 'VIEW') ORDER BY TABLE_TYPE, TABLE_NAME".into()
}

fn index_details(raw: MysqlResult) -> MysqlResult {
    let MysqlResult {
        columns,
        rows,
        truncated,
    } = raw;
    let get = |row: &[Option<String>], name: &str| {
        let index = columns
            .iter()
            .position(|column| column.eq_ignore_ascii_case(name))?;
        field(row, index).map(str::to_owned)
    };
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let unique = get(&row, "Non_unique").map(|value| {
                if value == "0" {
                    "YES".into()
                } else {
                    "NO".into()
                }
            });
            let visible = get(&row, "Visible").or_else(|| {
                get(&row, "Ignored").map(|value| {
                    if value == "YES" {
                        "NO".into()
                    } else {
                        "YES".into()
                    }
                })
            });
            vec![
                get(&row, "Key_name"),
                unique,
                get(&row, "Seq_in_index"),
                get(&row, "Column_name"),
                get(&row, "Collation"),
                get(&row, "Index_type"),
                get(&row, "Sub_part"),
                visible,
                get(&row, "Expression"),
                get(&row, "Index_comment"),
            ]
        })
        .collect();
    rows.sort_by(|left, right| {
        field(left, 0).cmp(&field(right, 0)).then_with(|| {
            let position =
                |row: &[Option<String>]| field(row, 2).and_then(|value| value.parse::<u32>().ok());
            position(left).cmp(&position(right))
        })
    });
    MysqlResult {
        columns: [
            "Index",
            "Unique",
            "Position",
            "Column",
            "Direction",
            "Method",
            "Prefix length",
            "Visible",
            "Expression",
            "Comment",
        ]
        .map(str::to_owned)
        .to_vec(),
        rows,
        truncated,
    }
}

fn structure_sql(table: &TableName, is_view: bool) -> Vec<String> {
    let schema = literal(table.schema.as_deref().unwrap_or_default());
    let name = literal(&table.name);
    let qualified = table.quoted(Kind::Mysql);
    let kind = if is_view { "VIEW" } else { "TABLE" };
    vec![
        format!(
            "SELECT COLUMN_NAME AS Column_name, COLUMN_TYPE AS Type, COLUMN_KEY AS Table_key, IS_NULLABLE AS Nullable, COLUMN_DEFAULT AS Default_value, EXTRA AS Attributes FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {name} ORDER BY ORDINAL_POSITION"
        ),
        if is_view {
            "SELECT NULL AS Key_name WHERE FALSE".into()
        } else {
            format!("SHOW INDEX FROM {qualified}")
        },
        format!(
            "SELECT k.CONSTRAINT_NAME AS Relation_name, CONCAT(k.TABLE_SCHEMA, '.', k.TABLE_NAME, '.', k.COLUMN_NAME) AS Source_column, CONCAT(k.REFERENCED_TABLE_SCHEMA, '.', k.REFERENCED_TABLE_NAME, '.', k.REFERENCED_COLUMN_NAME) AS Target_column, r.UPDATE_RULE AS On_change, r.DELETE_RULE AS On_remove FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME WHERE ((k.TABLE_SCHEMA = {schema} AND k.TABLE_NAME = {name}) OR (k.REFERENCED_TABLE_SCHEMA = {schema} AND k.REFERENCED_TABLE_NAME = {name})) ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION"
        ),
        format!(
            "SELECT CONSTRAINT_NAME AS Check_name, CHECK_CLAUSE AS Check_expression FROM information_schema.CHECK_CONSTRAINTS JOIN information_schema.TABLE_CONSTRAINTS tc USING (CONSTRAINT_SCHEMA, CONSTRAINT_NAME) WHERE tc.TABLE_SCHEMA = {schema} AND tc.TABLE_NAME = {name} AND tc.CONSTRAINT_TYPE = 'CHECK'"
        ),
        format!("SHOW CREATE {kind} {qualified}"),
    ]
}
