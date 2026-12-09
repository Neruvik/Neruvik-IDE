use super::{
    caption, credentials, fs, io, mpsc, pal, workspace, App, BTreeMap, Context, Dock, Duration,
    Frame, Instant, Path, Receiver, RichText, Sidebar, TryRecvError, Ui,
};
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};

const TIMEOUT: Duration = Duration::from_secs(60);
const SHOWN_ROWS: usize = 1000;
const DIR: &str = ".neruvik/sql";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Postgres,
    Mysql,
    Sqlite,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::Mysql => "MySQL / MariaDB",
            Self::Sqlite => "SQLite",
        }
    }

    fn version(self) -> &'static str {
        match self {
            Self::Postgres => "SHOW server_version",
            Self::Mysql => "SELECT VERSION() AS version",
            Self::Sqlite => "SELECT sqlite_version() AS version",
        }
    }

    fn tables(self) -> &'static str {
        match self {
            Self::Postgres => "SELECT table_schema || '.' || table_name AS name FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1",
            Self::Mysql => "SELECT table_name AS name FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY 1",
            Self::Sqlite => "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY 1",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Source {
    pub name: String,
    pub kind: Kind,
    pub host: String,
    pub port: String,
    pub user: String,
    pub database: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub fn command(root: &Path, source: &Source, sql: &str, password: Option<&str>) -> Command {
    let set = |command: &mut Command, flag: &str, value: &str| {
        if !value.trim().is_empty() {
            command.args([flag, value.trim()]);
        }
    };
    let mut command = match source.kind {
        Kind::Postgres => {
            let mut command = workspace::tool("psql");
            command.args(["-X", "-q", "--csv", "-v", "ON_ERROR_STOP=1"]);
            set(&mut command, "-h", &source.host);
            set(&mut command, "-p", &source.port);
            set(&mut command, "-U", &source.user);
            set(&mut command, "-d", &source.database);
            command.args(["-c", sql]);
            if let Some(password) = password {
                command.env("PGPASSWORD", password);
            }
            command
        }
        Kind::Mysql => {
            let mut command = workspace::tool("mysql");
            command.args(["--batch", "--default-character-set=utf8mb4"]);
            set(&mut command, "-h", &source.host);
            set(&mut command, "-P", &source.port);
            set(&mut command, "-u", &source.user);
            if !source.database.trim().is_empty() {
                command.arg(source.database.trim());
            }
            command.args(["-e", sql]);
            if let Some(password) = password {
                command.env("MYSQL_PWD", password);
            }
            command
        }
        Kind::Sqlite => {
            let mut command = workspace::tool("sqlite3");
            command.args(["-csv", "-header", "-bail"]);
            command.arg(source.path.trim()).arg(sql);
            command
        }
    };
    command.current_dir(root);
    command
}

pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (_, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

pub fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .map(|line| {
            line.split('\t')
                .map(|field| {
                    let mut out = String::new();
                    let mut chars = field.chars();
                    while let Some(c) = chars.next() {
                        if c == '\\' {
                            match chars.next() {
                                Some('n') => out.push('\n'),
                                Some('t') => out.push('\t'),
                                Some('0') => out.push('\0'),
                                Some(other) => out.push(other),
                                None => out.push('\\'),
                            }
                        } else {
                            out.push(c);
                        }
                    }
                    out
                })
                .collect()
        })
        .collect()
}

pub fn statement_at(text: &str, cursor: usize) -> String {
    let mut statements = Vec::new();
    let mut start = 0;
    let mut quote = None;
    for (index, c) in text.chars().enumerate() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"' | '`') => quote = Some(c),
            (None, ';') => {
                statements.push((start, index + 1));
                start = index + 1;
            }
            // Inside a quote, or an ordinary character.
            _ => {}
        }
    }
    statements.push((start, text.chars().count()));
    let slice = |(a, b): (usize, usize)| -> String {
        text.chars()
            .skip(a)
            .take(b - a)
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let position = statements
        .iter()
        .position(|&(a, b)| cursor >= a && cursor <= b)
        .unwrap_or(statements.len() - 1);
    statements[..=position]
        .iter()
        .rev()
        .map(|&range| slice(range))
        .find(|statement| !statement.trim_end_matches(';').trim().is_empty())
        .unwrap_or_default()
}

fn wait(mut command: Command) -> Result<(String, String, bool), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| t!("database.error.client_start", error = error).into_owned())?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read = |pipe: Option<std::process::ChildStdout>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = io::Read::read_to_string(&mut pipe, &mut text);
            }
            text
        })
    };
    let out = read(stdout);
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr {
            let _ = io::Read::read_to_string(&mut pipe, &mut text);
        }
        text
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(t!("database.error.timeout").into_owned());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok((
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
        status.success(),
    ))
}

/// Fails on settings or SQL that a client would take as an option or a meta-command.
fn check_input(source: &Source, sql: &str) -> Result<(), String> {
    let first = sql.trim_start().chars().next();
    match source.kind {
        Kind::Postgres if first == Some('\\') => {
            return Err(t!("database.error.psql_meta").into_owned());
        }
        Kind::Sqlite if first == Some('.') => {
            return Err(t!("database.error.sqlite_dot").into_owned());
        }
        _ => {}
    }
    let (name, error) = match source.kind {
        Kind::Mysql => (source.database.trim(), "database.error.name_dash"),
        Kind::Sqlite => (source.path.trim(), "database.error.path_dash"),
        Kind::Postgres => return Ok(()),
    };
    if name.starts_with('-') {
        return Err(t!(error).into_owned());
    }
    Ok(())
}

pub fn run(
    root: &Path,
    source: &Source,
    sql: &str,
    password: Option<&str>,
) -> Result<Table, String> {
    if source.kind == Kind::Sqlite && source.path.trim().is_empty() {
        return Err(t!("database.error.sqlite_path_missing").into_owned());
    }
    check_input(source, sql)?;
    let (stdout, stderr, success) = wait(command(root, source, sql, password))?;
    if !success {
        let error = stderr.trim();
        return Err(if error.is_empty() {
            t!("database.error.client_failed").into_owned()
        } else {
            error.to_owned()
        });
    }
    let mut rows = match source.kind {
        Kind::Mysql => parse_tsv(&stdout),
        Kind::Postgres | Kind::Sqlite => parse_csv(&stdout),
    };
    if rows.is_empty() {
        return Ok(Table::default());
    }
    let columns = rows.remove(0);
    Ok(Table { columns, rows })
}

const SERVICE: &str = "Neruvik Database";
/// The service name of passwords saved before the rename.
const LEGACY_SERVICE: &str = "Kern Database";

fn account(root: &Path, environment: &str, name: &str) -> String {
    format!("{}::{environment}::{name}", root.display())
}

fn entry(root: &Path, environment: &str, name: &str) -> Result<keyring::Entry, String> {
    credentials::entry(SERVICE, &account(root, environment, name))
}

fn password(root: &Path, environment: &str, name: &str) -> Option<String> {
    credentials::password(SERVICE, LEGACY_SERVICE, &account(root, environment, name)).ok()
}

enum Purpose {
    Query,
    Tables(String),
}

/// What a query job returns, with the server version when it listed tables.
type Finished = (Purpose, Result<Table, String>, Duration, Option<String>);

/// The first cell of a one-value result, shortened to the version number.
pub fn version_text(table: &Table) -> Option<String> {
    let value = table.rows.first()?.first()?.trim();
    let short = value
        .split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or(value)
        .trim_end_matches(',');
    (!short.is_empty()).then(|| short.to_owned())
}

#[derive(Default)]
pub struct Panel {
    job: Option<Receiver<Finished>>,
    pub result: Option<Result<Table, String>>,
    pub summary: String,
    selected: Option<String>,
    tables: BTreeMap<String, Vec<String>>,
    versions: BTreeMap<String, String>,
    draft: Source,
    secret: String,
    message: String,
}

impl App {
    fn database_sources(&self) -> Vec<Source> {
        self.workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.databases.get(&self.environment))
            .cloned()
            .unwrap_or_default()
    }

    fn selected_source(&self) -> Option<Source> {
        let sources = self.database_sources();
        sources
            .iter()
            .find(|source| Some(&source.name) == self.db.selected.as_ref())
            .or_else(|| sources.first())
            .cloned()
    }

    fn start_query(&mut self, source: Source, sql: String, purpose: Purpose, ctx: &Context) {
        if self.db.job.is_some() {
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let environment = self.environment.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let secret = password(&root, &environment, &source.name);
            let version = matches!(purpose, Purpose::Tables(_))
                .then(|| run(&root, &source, source.kind.version(), secret.as_deref()).ok())
                .flatten()
                .and_then(|table| version_text(&table));
            let started = Instant::now();
            let result = run(&root, &source, &sql, secret.as_deref());
            let _ = tx.send((purpose, result, started.elapsed(), version));
            ctx.request_repaint();
        });
        self.db.job = Some(rx);
    }

    pub(super) fn execute_sql_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if tab.relative.extension().and_then(|ext| ext.to_str()) != Some("sql") {
            return;
        }
        let selection = self.selected_text(ctx);
        let sql = selection.unwrap_or_else(|| statement_at(&tab.text, tab.cursor));
        self.dock = Some(Dock::Sql);
        if sql.trim().is_empty() {
            self.db.result = Some(Err(t!("database.error.no_query").into_owned()));
            return;
        }
        let Some(source) = self.selected_source() else {
            self.db.result = Some(Err(t!(
                "database.error.no_source",
                environment = self.environment
            )
            .into_owned()));
            self.sidebar = Sidebar::Databases;
            self.sidebar_open = true;
            return;
        };
        self.db.summary = format!(
            "{} · {}",
            source.name,
            sql.lines().next().unwrap_or_default()
        );
        self.start_query(source, sql, Purpose::Query, ctx);
    }

    pub(super) fn poll_database(&mut self) {
        let Some(received) = self.db.job.as_ref().map(Receiver::try_recv) else {
            return;
        };
        let (purpose, result, elapsed, version) = match received {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => (
                Purpose::Query,
                Err(t!("database.error.no_result").into_owned()),
                Duration::ZERO,
                None,
            ),
        };
        self.db.job = None;
        match purpose {
            Purpose::Tables(source) => match result {
                Ok(table) => {
                    if let Some(version) = version {
                        self.db.versions.insert(source.clone(), version);
                    }
                    self.db.tables.insert(
                        source,
                        table
                            .rows
                            .into_iter()
                            .filter_map(|row| row.into_iter().next())
                            .collect(),
                    );
                    self.db.message.clear();
                }
                Err(error) => self.db.message = error,
            },
            Purpose::Query => {
                if let Ok(table) = &result {
                    self.db.summary = format!(
                        "{} · {} · {} ms",
                        self.db.summary.split(" · ").next().unwrap_or_default(),
                        crate::i18n::plural("database.rows", table.rows.len()),
                        elapsed.as_millis()
                    );
                }
                self.db.result = Some(result);
                self.dock = Some(Dock::Sql);
            }
        }
    }

    pub(super) fn sql_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let sources = self.database_sources();
        let mut run = false;
        ui.horizontal(|ui| {
            ui.label(format!("SQL · {}", self.environment));
            let current = self.selected_source().map_or_else(
                || t!("database.sql.no_source").into_owned(),
                |source| source.name,
            );
            egui::ComboBox::from_id_salt("sql-source")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for source in &sources {
                        if ui
                            .selectable_label(
                                self.db.selected.as_ref() == Some(&source.name),
                                &source.name,
                            )
                            .clicked()
                        {
                            self.db.selected = Some(source.name.clone());
                        }
                    }
                });
            run = ui
                .add_enabled(
                    self.db.job.is_none(),
                    crate::theme::primary(egui::Button::new(t!("database.sql.run"))),
                )
                .on_hover_text(t!("database.sql.run.tooltip"))
                .clicked();
            if self.db.job.is_some() {
                ui.spinner();
            }
        });
        if run {
            self.execute_sql_tab(ctx);
        }
    }

    pub(super) fn sql_result(&self, ui: &mut Ui) {
        match &self.db.result {
            None => {
                ui.label(RichText::new(t!("database.sql.empty")).color(pal().muted));
            }
            Some(Err(error)) => {
                ui.add(
                    egui::Label::new(RichText::new(error).monospace().color(pal().error)).wrap(),
                );
            }
            Some(Ok(table)) => {
                ui.label(RichText::new(&self.db.summary).color(pal().muted));
                if table.columns.is_empty() {
                    ui.label(t!("database.sql.done"));
                    return;
                }
                egui::Grid::new("sql-grid").striped(true).show(ui, |ui| {
                    for column in &table.columns {
                        ui.label(RichText::new(column).monospace().strong());
                    }
                    ui.end_row();
                    for row in table.rows.iter().take(SHOWN_ROWS) {
                        for value in row {
                            ui.add(egui::Label::new(RichText::new(value).monospace()).truncate());
                        }
                        ui.end_row();
                    }
                });
                if table.rows.len() > SHOWN_ROWS {
                    ui.label(
                        RichText::new(t!(
                            "database.sql.shown",
                            shown = SHOWN_ROWS,
                            total = table.rows.len()
                        ))
                        .color(pal().muted),
                    );
                }
            }
        }
    }

    pub(super) fn database_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        self.sidebar_header(ui, &t!("database.panel.title"));
        let sources = self.database_sources();
        let mut action = None;
        Frame::new().inner_margin(12.0).show(ui, |ui| {
            ui.label(
                RichText::new(t!(
                    "database.panel.environment",
                    environment = self.environment
                ))
                .size(12.0)
                .color(pal().muted),
            );
            ui.add_space(6.0);
            if sources.is_empty() {
                ui.label(RichText::new(t!("database.panel.no_sources")).color(pal().muted));
            }
            for source in &sources {
                if let Some(clicked) = self.db.source_row(ui, source) {
                    action = Some(clicked);
                }
            }
            ui.add_space(8.0);
            if !self.db.message.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.db.message)
                            .color(pal().amber)
                            .size(12.0),
                    )
                    .wrap(),
                );
            }
            if ui.button(t!("database.panel.new_file")).clicked() {
                action = Some(Action::NewFile);
            }
            ui.separator();
            caption(ui, &t!("database.panel.source_caption"));
            self.db.source_form(ui);
            ui.horizontal(|ui| {
                if ui
                    .add(crate::theme::primary(egui::Button::new(t!(
                        "database.panel.save_source"
                    ))))
                    .clicked()
                {
                    action = Some(Action::Save);
                }
                if sources.iter().any(|s| s.name == self.db.draft.name)
                    && ui.button(t!("database.panel.remove")).clicked()
                {
                    action = Some(Action::Remove);
                }
            });
            ui.label(
                RichText::new(t!("database.panel.note"))
                    .size(11.0)
                    .color(pal().muted),
            );
        });
        match action {
            Some(Action::Tables(source)) => {
                self.db.selected = Some(source.name.clone());
                let sql = source.kind.tables().to_owned();
                let name = source.name.clone();
                self.start_query(source, sql, Purpose::Tables(name), ctx);
            }
            Some(Action::Preview(source, table)) => {
                self.db.summary = format!("{} · {table}", source.name);
                let sql = format!("SELECT * FROM {table} LIMIT 100");
                self.start_query(source, sql, Purpose::Query, ctx);
            }
            Some(Action::Edit(source)) => {
                self.db.draft = source;
                self.db.secret.clear();
            }
            Some(Action::Save) => self.save_source(false),
            Some(Action::Remove) => self.save_source(true),
            Some(Action::NewFile) => self.new_sql_file(),
            None => {}
        }
    }

    fn save_source(&mut self, remove: bool) {
        let result = (|| -> Result<(), String> {
            let draft = self.db.draft.clone();
            if draft.name.trim().is_empty() {
                return Err(t!("database.error.name_missing").into_owned());
            }
            let workspace = self
                .workspace
                .as_mut()
                .ok_or_else(|| t!("database.error.no_project").into_owned())?;
            if !remove && !self.db.secret.is_empty() {
                entry(workspace.root(), &self.environment, &draft.name)?
                    .set_password(&self.db.secret)
                    .map_err(|e| t!("database.error.credentials", error = e).into_owned())?;
                self.db.secret.clear();
            }
            let mut settings = workspace.settings.clone();
            let sources = settings
                .databases
                .entry(self.environment.clone())
                .or_default();
            sources.retain(|source| source.name != draft.name);
            if !remove {
                sources.push(draft);
            }
            workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings)
                .map_err(|e| t!("database.error.settings", error = e).into_owned())?;
            workspace.settings = settings;
            Ok(())
        })();
        self.db.message = result.err().unwrap_or_else(|| {
            if remove {
                t!("database.message.removed").into_owned()
            } else {
                t!("database.message.saved").into_owned()
            }
        });
    }

    fn new_sql_file(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let name = self
            .selected_source()
            .map_or("query".to_owned(), |source| source.name)
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>();
        let mut path = root.join(DIR).join(format!("{name}.sql"));
        let mut index = 2;
        while path.exists() {
            path = root.join(DIR).join(format!("{name}-{index}.sql"));
            index += 1;
        }
        let result = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&path, "SELECT 1;\n"));
        match result {
            Ok(()) => {
                if let Ok(relative) = path.strip_prefix(&root) {
                    self.open_tab(relative);
                }
            }
            Err(error) => {
                self.db.message = t!("database.error.sql_file", error = error).into_owned();
            }
        }
    }
}

enum Action {
    Tables(Source),
    Preview(Source, String),
    Edit(Source),
    Save,
    Remove,
    NewFile,
}

impl Panel {
    /// A data source with its kind and version, and its tables once listed.
    fn source_row(&self, ui: &mut Ui, source: &Source) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            if ui
                .link(RichText::new(&source.name).strong().color(pal().ink))
                .on_hover_text(t!("database.source.tables.tooltip"))
                .clicked()
            {
                action = Some(Action::Tables(source.clone()));
            }
            let kind = match self.versions.get(&source.name) {
                Some(version) => format!("{} {version}", source.kind.title()),
                None => source.kind.title().to_owned(),
            };
            ui.label(RichText::new(kind).size(11.5).color(pal().muted));
            if ui
                .add(crate::theme::compact(t!("database.source.edit")))
                .clicked()
            {
                action = Some(Action::Edit(source.clone()));
            }
        });
        for table in self.tables.get(&source.name).into_iter().flatten() {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if ui
                    .link(RichText::new(table).monospace().size(12.0))
                    .on_hover_text("SELECT * … LIMIT 100")
                    .clicked()
                {
                    action = Some(Action::Preview(source.clone(), table.clone()));
                }
            });
        }
        action
    }

    /// The fields of the source being edited: a file for SQLite, a server otherwise.
    fn source_form(&mut self, ui: &mut Ui) {
        let draft = &mut self.draft;
        egui::Grid::new("db-form")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label(t!("database.form.name"));
                ui.add(crate::theme::input(&mut draft.name));
                ui.end_row();
                ui.label(t!("database.form.kind"));
                egui::ComboBox::from_id_salt("db-kind")
                    .selected_text(draft.kind.title())
                    .show_ui(ui, |ui| {
                        for kind in [Kind::Postgres, Kind::Mysql, Kind::Sqlite] {
                            ui.selectable_value(&mut draft.kind, kind, kind.title());
                        }
                    });
                ui.end_row();
                if draft.kind == Kind::Sqlite {
                    ui.label(t!("database.form.file"));
                    ui.add(crate::theme::input(&mut draft.path).hint_text("data/app.db"));
                    ui.end_row();
                    return;
                }
                for (label, value, hint) in [
                    ("Host".into(), &mut draft.host, "localhost"),
                    ("Port".into(), &mut draft.port, ""),
                    (t!("database.form.user"), &mut draft.user, ""),
                    (t!("database.form.database"), &mut draft.database, ""),
                ] {
                    ui.label(label);
                    ui.add(crate::theme::input(value).hint_text(hint));
                    ui.end_row();
                }
                ui.label(t!("database.form.password"));
                ui.add(
                    crate::theme::input(&mut self.secret)
                        .password(true)
                        .hint_text(t!("database.form.password.hint")),
                );
                ui.end_row();
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_like_input_is_refused() {
        let source = |kind, database: &str, path: &str| Source {
            kind,
            database: database.into(),
            path: path.into(),
            ..Source::default()
        };
        let lite = source(Kind::Sqlite, "", "a.db");
        assert!(check_input(&lite, "SELECT 1").is_ok());
        assert!(check_input(&lite, "  .shell id").is_err());
        assert!(check_input(&source(Kind::Sqlite, "", "-init"), "SELECT 1").is_err());
        assert!(check_input(&source(Kind::Mysql, "-e", ""), "SELECT 1").is_err());
        assert!(check_input(&source(Kind::Mysql, "shop", ""), "SELECT 1").is_ok());
        let pg = source(Kind::Postgres, "", "");
        assert!(check_input(&pg, "\\! id").is_err());
        assert!(check_input(&pg, "SELECT 1").is_ok());
    }

    fn args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn commands_pass_connection_and_password() {
        let root = Path::new("/p");
        let source = Source {
            name: "app".into(),
            kind: Kind::Postgres,
            host: "db".into(),
            port: "5433".into(),
            user: "neruvik".into(),
            database: "shop".into(),
            path: String::new(),
        };
        let command = command(root, &source, "SELECT 1", Some("secret"));
        assert_eq!(
            args(&command),
            [
                "-X",
                "-q",
                "--csv",
                "-v",
                "ON_ERROR_STOP=1",
                "-h",
                "db",
                "-p",
                "5433",
                "-U",
                "neruvik",
                "-d",
                "shop",
                "-c",
                "SELECT 1"
            ]
        );
        assert!(command
            .get_envs()
            .any(|(key, value)| key == "PGPASSWORD" && value == Some("secret".as_ref())));
        let mysql = super::command(
            root,
            &Source {
                kind: Kind::Mysql,
                host: String::new(),
                ..source
            },
            "SHOW TABLES",
            None,
        );
        assert_eq!(
            args(&mysql),
            [
                "--batch",
                "--default-character-set=utf8mb4",
                "-P",
                "5433",
                "-u",
                "neruvik",
                "shop",
                "-e",
                "SHOW TABLES"
            ]
        );
    }

    #[test]
    fn csv_and_tsv_outputs_parse() {
        assert_eq!(
            parse_csv("id,name\r\n1,\"a, \"\"b\"\"\"\n2,\"multi\nline\"\n"),
            [
                vec!["id", "name"],
                vec!["1", "a, \"b\""],
                vec!["2", "multi\nline"]
            ]
        );
        assert_eq!(
            parse_tsv("id\tnote\n1\ta\\tb\\nc\n"),
            [vec!["id", "note"], vec!["1", "a\tb\nc"]]
        );
    }

    #[test]
    fn statement_under_cursor() {
        let text = "SELECT 1;\nSELECT ';' AS x;\n\nSELECT 3";
        assert_eq!(statement_at(text, 2), "SELECT 1;");
        assert_eq!(statement_at(text, 14), "SELECT ';' AS x;");
        assert_eq!(statement_at(text, text.chars().count()), "SELECT 3");
        assert_eq!(statement_at("SELECT 1;\n\n", 11), "SELECT 1;");
    }

    #[test]
    fn versions_are_shortened() {
        let table = |value: &str| Table {
            columns: vec!["version".into()],
            rows: vec![vec![value.into()]],
        };
        assert_eq!(
            version_text(&table("16.2 (Debian 16.2-1.pgdg120+2)")).as_deref(),
            Some("16.2")
        );
        assert_eq!(
            version_text(&table("PostgreSQL 15.4, compiled by gcc")).as_deref(),
            Some("15.4")
        );
        assert_eq!(version_text(&table("8.0.36")).as_deref(), Some("8.0.36"));
        assert_eq!(version_text(&table("")), None);
    }

    #[test]
    fn sqlite_runs_for_real_when_installed() {
        if workspace::tool("sqlite3").arg("-version").output().is_err() {
            eprintln!("sqlite3 not installed, skipping");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let source = Source {
            name: "local".into(),
            kind: Kind::Sqlite,
            path: "app.db".into(),
            ..Source::default()
        };
        run(temp.path(), &source, "CREATE TABLE items(id INTEGER, name TEXT); INSERT INTO items VALUES (1, 'a, \"b\"'), (2, 'zażółć');", None).unwrap();
        let table = run(
            temp.path(),
            &source,
            "SELECT * FROM items ORDER BY id",
            None,
        )
        .unwrap();
        assert_eq!(table.columns, ["id", "name"]);
        assert_eq!(table.rows, [vec!["1", "a, \"b\""], vec!["2", "zażółć"]]);
        let tables = run(temp.path(), &source, Kind::Sqlite.tables(), None).unwrap();
        assert_eq!(tables.rows, [vec!["items"]]);
        let version = run(temp.path(), &source, Kind::Sqlite.version(), None).unwrap();
        assert!(version_text(&version).is_some_and(|v| v.starts_with('3')));
        let error = run(temp.path(), &source, "SELECT * FROM missing", None).unwrap_err();
        assert!(error.contains("missing"), "{error}");
    }
}
