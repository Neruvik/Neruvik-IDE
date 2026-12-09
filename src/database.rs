mod csv;
mod driver;
mod mysql;
mod postgres;
mod result;
mod sqlite;
mod worker;

use super::{
    caption, credentials, fs, pal, workspace, App, BTreeMap, Context, Dock, Frame, Instant, Path,
    RichText, Sidebar, TryRecvError, Ui,
};
use driver::{Connection, Row};
use result::{Output, Rest};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use worker::{Cancel, Command, Event, Worker};

/// Rows read per page of a result.
const PAGE_ROWS: usize = 500;
/// The most rows the result grid holds; the CSV export writes the whole result.
const MAX_ROWS: usize = 100_000;
/// The most table names listed for one source.
const LISTED_TABLES: usize = 10_000;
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

    fn tables(self) -> &'static str {
        match self {
            Self::Postgres => "SELECT table_schema, table_name FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2",
            Self::Mysql => "SELECT table_name AS name FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY 1",
            Self::Sqlite => "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY 1",
        }
    }
}

/// Encryption of a server connection, named after `psql`'s `sslmode`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Tls {
    Disable,
    /// Encrypted when the server offers it, without checking its certificate.
    #[default]
    Prefer,
    /// Always encrypted, without checking the certificate.
    Require,
    /// Encrypted, with the certificate checked against public authorities and the host name.
    VerifyFull,
}

impl Tls {
    const ALL: [Self; 4] = [Self::Disable, Self::Prefer, Self::Require, Self::VerifyFull];

    /// The mode for a PostgreSQL source saved before the setting existed, from the
    /// `PGSSLMODE` and `PGSSLROOTCERT` that `psql` read for it. A check of the
    /// certificate (`verify-*`, or `require` with a root CA file) used the root CA
    /// file, which the driver does not read: the user chooses a mode instead.
    fn legacy(mode: Option<&str>, root_certificate: bool) -> Result<Self, String> {
        let mode = mode.map_or("prefer", str::trim);
        match mode {
            "disable" => Ok(Self::Disable),
            "allow" | "prefer" | "" => Ok(Self::Prefer),
            "require" if !root_certificate => Ok(Self::Require),
            _ => Err(t!("database.error.tls_choice", mode = mode).into_owned()),
        }
    }

    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Disable => t!("database.tls.disable"),
            Self::Prefer => t!("database.tls.prefer"),
            Self::Require => t!("database.tls.require"),
            Self::VerifyFull => t!("database.tls.verify_full"),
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
    /// Missing in sources saved before the encryption setting existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
}

/// Whether libpq would find a root CA file: `PGSSLROOTCERT`, or its default
/// `~/.postgresql/root.crt` (`%APPDATA%\\postgresql\\root.crt` on Windows).
fn libpq_root_certificate() -> bool {
    if std::env::var_os("PGSSLROOTCERT").is_some() {
        return true;
    }
    let default = if cfg!(windows) {
        std::env::var_os("APPDATA").map(|dir| Path::new(&dir).join("postgresql").join("root.crt"))
    } else {
        std::env::var_os("HOME").map(|dir| Path::new(&dir).join(".postgresql").join("root.crt"))
    };
    default.is_some_and(|path| path.exists())
}

impl Source {
    /// The encryption of the connection. A saved mode always wins; a PostgreSQL source
    /// saved without one goes on as `psql` did for it, as far as the driver can.
    ///
    /// # Errors
    ///
    /// The user must choose a mode for the source, as its environment asked `psql` for
    /// a check this driver cannot repeat.
    pub fn encryption(&self) -> Result<Tls, String> {
        match (self.tls, self.kind) {
            (Some(tls), _) => Ok(tls),
            (None, Kind::Postgres) => Tls::legacy(
                std::env::var("PGSSLMODE").ok().as_deref(),
                libpq_root_certificate(),
            ),
            (None, Kind::Mysql | Kind::Sqlite) => Ok(Tls::Prefer),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
}

/// A table from a source's listing; PostgreSQL lists its schema in a column of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TableName {
    schema: Option<String>,
    name: String,
}

impl TableName {
    /// A row of the listing: the table name, or the schema and the table name.
    fn from_row(row: Row) -> Option<Self> {
        let mut values = row.into_iter();
        let first = values.next().flatten()?;
        Some(match values.next().flatten() {
            Some(name) => Self {
                schema: Some(first),
                name,
            },
            None => Self {
                schema: None,
                name: first,
            },
        })
    }

    /// The name as the panel shows it; only the display joins schema and table.
    fn display(&self) -> String {
        match &self.schema {
            Some(schema) => format!("{schema}.{}", self.name),
            None => self.name.clone(),
        }
    }

    /// The name quoted for the SQL dialect of the source.
    fn quoted(&self, kind: Kind) -> String {
        let quote = |part: &str, mark: char| {
            let doubled = part.replace(mark, &format!("{mark}{mark}"));
            format!("{mark}{doubled}{mark}")
        };
        let mark = if kind == Kind::Mysql { '`' } else { '"' };
        match &self.schema {
            Some(schema) => format!("{}.{}", quote(schema, mark), quote(&self.name, mark)),
            None => quote(&self.name, mark),
        }
    }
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
    /// A query whose result the dock shows under this summary: the source and the
    /// first line of the SQL.
    Query(String),
    Tables(String),
}

/// What the interface waits for from a worker.
enum Wait {
    Query(Purpose),
    Page,
    Export,
}

struct Pending {
    key: String,
    id: u64,
    started: Instant,
    wait: Wait,
    /// Why a cancel request did not reach the server; the request keeps running.
    note: Option<String>,
    /// Stops work the panel runs on a thread of its own, such as writing a CSV file.
    stop: Option<Arc<AtomicBool>>,
}

impl Pending {
    fn new(key: String, id: u64, wait: Wait) -> Self {
        Self {
            key,
            id,
            started: Instant::now(),
            wait,
            note: None,
            stop: None,
        }
    }
}

/// What a background thread of the panel reports about request `id` of a source.
enum Notice {
    /// The cancel request did not reach the server.
    CancelFailed(String),
    /// A CSV export written without the worker ended.
    Exported(Result<(PathBuf, u64), String>),
}

/// A report from a background thread: source key, request id, notice.
type Report = (String, u64, Notice);

/// Reports from background threads, read on the next frame.
struct Notices {
    sender: Sender<Report>,
    inbox: Receiver<Report>,
}

impl Default for Notices {
    fn default() -> Self {
        let (sender, inbox) = mpsc::channel();
        Self { sender, inbox }
    }
}

fn notify(notices: &Sender<Report>, ctx: &Context, key: String, id: u64, notice: Notice) {
    // A send fails only once the panel is gone, and nobody is left to tell.
    let _ = notices.send((key, id, notice));
    ctx.request_repaint();
}

/// A version string shortened to its number.
pub fn short_version(value: &str) -> Option<String> {
    let value = value.trim();
    let short = value
        .split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or(value)
        .trim_end_matches(',');
    (!short.is_empty()).then(|| short.to_owned())
}

/// The connection of one source, held open by its worker thread.
struct Link {
    source: Source,
    worker: Worker,
    cancel: Option<Cancel>,
}

#[derive(Default)]
pub struct Panel {
    links: BTreeMap<String, Link>,
    pending: Option<Pending>,
    next_id: u64,
    result: Option<Result<Output, String>>,
    selected: Option<String>,
    tables: BTreeMap<String, Vec<TableName>>,
    notices: Notices,
    versions: BTreeMap<String, String>,
    draft: Source,
    secret: String,
    message: String,
}

fn open(
    root: &Path,
    source: &Source,
    password: Option<&str>,
) -> Result<Box<dyn Connection>, String> {
    Ok(match source.kind {
        Kind::Sqlite => Box::new(sqlite::Sqlite::open(root, &source.path)?),
        Kind::Postgres => Box::new(postgres::Postgres::connect(source, password)?),
        Kind::Mysql => Box::new(mysql::Mysql::connect(source, password)?),
    })
}

impl Panel {
    /// The worker of a source, started again when its settings changed.
    fn link(
        &mut self,
        key: &str,
        source: &Source,
        root: &Path,
        environment: &str,
        ctx: &Context,
    ) -> &Link {
        if self
            .links
            .get(key)
            .is_some_and(|link| &link.source != source)
        {
            self.unlink(key, ctx);
        }
        self.links.entry(key.to_owned()).or_insert_with(|| {
            let (root, environment, settings) =
                (root.to_path_buf(), environment.to_owned(), source.clone());
            let connect = Box::new(move || {
                let secret = match settings.kind {
                    Kind::Sqlite => None,
                    Kind::Postgres | Kind::Mysql => password(&root, &environment, &settings.name),
                };
                open(&root, &settings, secret.as_deref())
            });
            let ctx = ctx.clone();
            Link {
                source: source.clone(),
                worker: worker::spawn(connect, move || ctx.request_repaint()),
                cancel: None,
            }
        })
    }

    /// Ends the worker of a source and what waits for it. A statement it runs is
    /// interrupted, as the worker sees its channel close only between pages. Its open
    /// result keeps the rows read so far, but no more can be read or exported.
    fn unlink(&mut self, key: &str, ctx: &Context) {
        let pending = self.pending.take_if(|pending| pending.key == key);
        if let Some(link) = self.links.remove(key) {
            // Closed first: a worker that has not started the request yet then never
            // does, and one that has sent its cancel handle has it taken below.
            link.worker.close();
            if let Some(pending) = &pending {
                if let Some(stop) = &pending.stop {
                    stop.store(true, Ordering::Relaxed);
                }
                let cancel = link.cancel.or_else(|| link.worker.cancel_handle());
                if let Some(cancel) = cancel {
                    self.interrupt(cancel, pending.key.clone(), pending.id, ctx);
                }
            }
        }
        if let Some(Ok(output)) = &mut self.result {
            if output.key == key && output.rest == Rest::Open {
                output.close(
                    Some(t!("database.result.connection_closed").into_owned()),
                    false,
                );
            }
        }
    }

    /// Handles what the panel's own threads reported; exports become worker events.
    fn take_notices(&mut self) -> Vec<(String, Event)> {
        let notices: Vec<Report> = self.notices.inbox.try_iter().collect();
        let mut events = Vec::new();
        for (key, id, notice) in notices {
            match notice {
                Notice::CancelFailed(error) => {
                    let error = t!("database.error.cancel_request", error = error).into_owned();
                    let pending = self
                        .pending
                        .as_mut()
                        .filter(|pending| pending.key == key && pending.id == id);
                    match pending {
                        Some(pending) => pending.note = Some(error),
                        // The request was dropped with its source's worker.
                        None => self.message = error,
                    }
                }
                Notice::Exported(result) => events.push((key, Event::Exported { id, result })),
            }
        }
        events
    }

    /// Takes the pending request this event answers.
    fn answered(&mut self, key: &str, id: u64) -> Option<Pending> {
        self.pending
            .take_if(|pending| pending.key == key && pending.id == id)
    }

    fn output(&mut self, id: u64) -> Option<&mut Output> {
        match &mut self.result {
            Some(Ok(output)) if output.id == id => Some(output),
            _ => None,
        }
    }

    /// Handles one event of a worker.
    fn receive(&mut self, key: &str, event: Event) {
        match event {
            Event::Connected { version, cancel } => {
                let Some(link) = self.links.get_mut(key) else {
                    return;
                };
                if let Some(version) = version {
                    self.versions.insert(link.source.name.clone(), version);
                }
                link.cancel = Some(cancel);
            }
            Event::Page {
                id,
                columns,
                rows,
                last,
            } => {
                let Some(pending) = self.answered(key, id) else {
                    return;
                };
                let rest = if last { Rest::Complete } else { Rest::Open };
                match pending.wait {
                    Wait::Query(Purpose::Tables(source)) => {
                        if !last {
                            self.stop(key);
                        }
                        self.message = if last {
                            String::new()
                        } else {
                            t!("database.message.tables_shown", count = rows.len()).into_owned()
                        };
                        let names = rows.into_iter().filter_map(TableName::from_row);
                        self.tables.insert(source, names.collect());
                    }
                    Wait::Query(Purpose::Query(summary)) => {
                        let table = Table { columns, rows };
                        let elapsed = pending.started.elapsed();
                        let mut output = Output::new(key, id, table, rest, elapsed);
                        output.summary = summary;
                        self.result = Some(Ok(output));
                    }
                    Wait::Page | Wait::Export => {
                        if let Some(output) = self.output(id) {
                            output.table.rows.extend(rows);
                            output.rest = rest;
                        }
                    }
                }
            }
            Event::Failed { id, error } => {
                let Some(pending) = self.answered(key, id) else {
                    // Nothing waits for it, such as a result closed by a new query:
                    // tell it on the result it concerns.
                    if let Some(output) = self.output(id).filter(|output| output.key == key) {
                        output.close(Some(error), true);
                    }
                    return;
                };
                match pending.wait {
                    Wait::Query(Purpose::Tables(_)) => self.message = error,
                    Wait::Query(Purpose::Query(_)) => self.result = Some(Err(error)),
                    Wait::Page | Wait::Export => {
                        if let Some(output) = self.output(id) {
                            output.close(Some(error), true);
                        }
                    }
                }
            }
            Event::Exported { id, result } => {
                self.answered(key, id);
                if let Some(output) = self.output(id) {
                    match result {
                        Ok((path, rows)) => output.close(
                            Some(
                                t!(
                                    "database.result.exported",
                                    rows = crate::i18n::plural("database.rows", rows),
                                    path = path.display()
                                )
                                .into_owned(),
                            ),
                            false,
                        ),
                        Err(error) => output.close(Some(error), true),
                    }
                }
            }
        }
    }

    /// Shows an error in place of the result, closing an open one first so that its
    /// cursor does not keep holding the connection.
    fn show_error(&mut self, error: String) {
        if let Some(Ok(output)) = &self.result {
            if output.rest == Rest::Open {
                self.stop(&output.key);
            }
        }
        self.result = Some(Err(error));
    }

    /// Closes the open result of a source, freeing its connection.
    fn stop(&self, key: &str) {
        if let Some(link) = self.links.get(key) {
            let _ = link.worker.commands.send(Command::Stop);
        }
    }

    /// Interrupts what the worker of the pending request is running, and the panel's
    /// own work for it; a cancel request that fails is shown with the request. Never
    /// waits for the driver.
    fn cancel(&self, ctx: &Context) {
        let Some(pending) = &self.pending else {
            return;
        };
        if let Some(stop) = &pending.stop {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(cancel) = self
            .links
            .get(&pending.key)
            .and_then(|link| link.cancel.clone())
        {
            self.interrupt(cancel, pending.key.clone(), pending.id, ctx);
        }
    }

    /// Sends a cancel for request `id` on a thread of its own and reports a failure.
    fn interrupt(&self, cancel: Cancel, key: String, id: u64, ctx: &Context) {
        let (notices, ctx) = (self.notices.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Err(error) = cancel.cancel(id) {
                notify(&notices, &ctx, key, id, Notice::CancelFailed(error));
            }
        });
    }

    /// Whether the pending request can be interrupted yet: not while connecting.
    fn cancellable(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| {
            pending.stop.is_some()
                || self
                    .links
                    .get(&pending.key)
                    .is_some_and(|link| link.cancel.is_some())
        })
    }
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

    fn start_query(&mut self, source: &Source, sql: &str, purpose: Purpose, ctx: &Context) {
        if self.db.pending.is_some() {
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let key = format!("{}/{}", self.environment, source.name);
        let want = match purpose {
            Purpose::Query(_) => PAGE_ROWS,
            Purpose::Tables(_) => LISTED_TABLES,
        };
        self.db.next_id += 1;
        let id = self.db.next_id;
        let command = || Command::Query {
            id,
            sql: sql.to_owned(),
            want,
        };
        let link = self.db.link(&key, source, &root, &self.environment, ctx);
        if link.worker.commands.send(command()).is_err() {
            // The worker thread ended; start a new one.
            self.db.unlink(&key, ctx);
            let link = self.db.link(&key, source, &root, &self.environment, ctx);
            if link.worker.commands.send(command()).is_err() {
                self.db.message = t!("database.error.worker_start").into_owned();
                return;
            }
        }
        // The worker closes the open result of this source before the new query. A new
        // query replaces the result of another source too: close it, or its cursor
        // keeps holding the connection, and SQLite's lock on the file, until then.
        let replaces = matches!(purpose, Purpose::Query(_));
        if let Some(Ok(output)) = &mut self.db.result {
            if output.rest == Rest::Open && (output.key == key || replaces) {
                if output.key != key {
                    if let Some(link) = self.db.links.get(&output.key) {
                        let _ = link.worker.commands.send(Command::Stop);
                    }
                }
                output.close(Some(t!("database.result.replaced").into_owned()), false);
            }
        }
        self.db.pending = Some(Pending::new(key, id, Wait::Query(purpose)));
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
            self.db
                .show_error(t!("database.error.no_query").into_owned());
            return;
        }
        let Some(source) = self.selected_source() else {
            let error = t!("database.error.no_source", environment = self.environment);
            self.db.show_error(error.into_owned());
            self.sidebar = Sidebar::Databases;
            self.sidebar_open = true;
            return;
        };
        let summary = format!(
            "{} · {}",
            source.name,
            sql.lines().next().unwrap_or_default()
        );
        self.start_query(&source, &sql, Purpose::Query(summary), ctx);
    }

    pub(super) fn poll_database(&mut self) {
        let mut events = self.db.take_notices();
        for (key, link) in &self.db.links {
            loop {
                match link.worker.events.try_recv() {
                    Ok(event) => events.push((key.clone(), event)),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if let Some(pending) = self.db.pending.as_ref().filter(|p| &p.key == key) {
                            let error = t!("database.error.no_result").into_owned();
                            events.push((
                                key.clone(),
                                Event::Failed {
                                    id: pending.id,
                                    error,
                                },
                            ));
                        }
                        break;
                    }
                }
            }
        }
        for (key, event) in events {
            let query =
                matches!(event, Event::Page { .. } | Event::Failed { .. })
                    && self.db.pending.as_ref().is_some_and(|pending| {
                        matches!(pending.wait, Wait::Query(Purpose::Query(_)))
                    });
            self.db.receive(&key, event);
            if query && self.db.pending.is_none() {
                self.dock = Some(Dock::Sql);
            }
        }
    }

    pub(super) fn sql_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let sources = self.database_sources();
        let (mut run, mut cancel) = (false, false);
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
                    self.db.pending.is_none(),
                    crate::theme::primary(egui::Button::new(t!("database.sql.run"))),
                )
                .on_hover_text(t!("database.sql.run.tooltip"))
                .clicked();
            if self.db.pending.is_some() {
                ui.spinner();
                cancel = ui
                    .add_enabled(
                        self.db.cancellable(),
                        egui::Button::new(t!("database.result.cancel")),
                    )
                    .on_hover_text(t!("database.result.cancel.tooltip"))
                    .clicked();
            }
        });
        if run {
            self.execute_sql_tab(ctx);
        }
        if cancel {
            self.db.cancel(ctx);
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
                let name = source.name.clone();
                self.start_query(&source, source.kind.tables(), Purpose::Tables(name), ctx);
            }
            Some(Action::Preview(source, table)) => {
                let summary = format!("{} · {}", source.name, table.display());
                let sql = format!("SELECT * FROM {}", table.quoted(source.kind));
                self.start_query(&source, &sql, Purpose::Query(summary), ctx);
            }
            Some(Action::Edit(source)) => {
                self.db.draft = source;
                self.db.secret.clear();
            }
            Some(Action::Save) => self.save_source(false, ctx),
            Some(Action::Remove) => self.save_source(true, ctx),
            Some(Action::NewFile) => self.new_sql_file(),
            None => {}
        }
    }

    fn save_source(&mut self, remove: bool, ctx: &Context) {
        let result = (|| -> Result<(), String> {
            let draft = self.db.draft.clone();
            let key = format!("{}/{}", self.environment, draft.name);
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
            // The password may have changed: connect again on the next query, also
            // when the settings below cannot be saved.
            self.db.unlink(&key, ctx);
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
    Preview(Source, TableName),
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
                    .link(RichText::new(table.display()).monospace().size(12.0))
                    .on_hover_text(t!("database.source.preview.tooltip"))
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
                ui.label(t!("database.form.tls"));
                // Saving the form keeps the mode shown, so it no longer depends on the
                // environment.
                // A source that must choose starts from the mode that checks the most.
                let mut tls = draft.encryption().unwrap_or(Tls::VerifyFull);
                egui::ComboBox::from_id_salt("db-tls")
                    .selected_text(tls.title())
                    .show_ui(ui, |ui| {
                        for mode in Tls::ALL {
                            ui.selectable_value(&mut tls, mode, mode.title());
                        }
                    });
                draft.tls = Some(tls);
                ui.end_row();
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
    use std::time::Duration;

    /// An app with a project whose two sources open the same SQLite file.
    fn app_with_two_sources(root: &Path, ctx: &Context) -> (App, Source, Source) {
        let mut app = App::new(ctx, None);
        app.recent_path = None;
        app.open_project(root, ctx);
        let first = Source {
            name: "first".into(),
            kind: Kind::Sqlite,
            path: "app.db".into(),
            ..Source::default()
        };
        let second = Source {
            name: "second".into(),
            ..first.clone()
        };
        let environment = app.environment.clone();
        app.workspace
            .as_mut()
            .expect("project opened")
            .settings
            .databases
            .insert(environment, vec![first.clone(), second.clone()]);
        (app, first, second)
    }

    /// Runs a query the way the SQL bar does and waits for its answer.
    fn query(app: &mut App, ctx: &Context, source: &Source, sql: &str) {
        app.start_query(source, sql, Purpose::Query(sql.to_owned()), ctx);
        assert!(app.db.pending.is_some(), "{}", app.db.message);
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.db.pending.is_some() {
            assert!(Instant::now() < deadline, "no answer to {sql}");
            std::thread::sleep(Duration::from_millis(10));
            app.poll_database();
        }
    }

    /// PR #45 review, P1: a result of source A replaced by a result of source B
    /// keeps A's cursor open, and with it SQLite's read lock on the file.
    #[test]
    fn a_replaced_result_of_another_source_releases_its_lock() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let file = temp.path().join("app.db");
        rusqlite::Connection::open(&file)
            .and_then(|db| {
                db.execute_batch(
                    "CREATE TABLE items (id INTEGER);
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 501)
                     INSERT INTO items SELECT i FROM n;
                     CREATE TABLE notes (id INTEGER);",
                )
            })
            .expect("database");
        let ctx = Context::default();
        let (mut app, first, second) = app_with_two_sources(temp.path(), &ctx);
        query(&mut app, &ctx, &first, "SELECT id FROM items");
        let first_open = app
            .db
            .result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|output| output.rest);
        assert_eq!(first_open, Some(Rest::Open), "the first cursor stays open");
        query(&mut app, &ctx, &second, "SELECT 1");
        let shown = app
            .db
            .result
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let second_key = format!("{}/{}", app.environment, second.name);
        assert_eq!(shown.map(|output| output.key.clone()), Some(second_key));
        let writer = rusqlite::Connection::open(&file).expect("writer");
        let written = writer.execute("INSERT INTO notes VALUES (1)", []);
        assert!(
            written.is_ok(),
            "the replaced result still locks the file: {written:?}"
        );
    }

    /// PR #45 review, P2: "Cancel" interrupts whatever the connection runs when the
    /// request lands, so a cancel meant for a query that already ended stops the next one.
    #[test]
    fn a_late_cancel_does_not_stop_the_next_query() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let ctx = Context::default();
        let (mut app, first, _) = app_with_two_sources(temp.path(), &ctx);
        query(&mut app, &ctx, &first, "SELECT 1");
        let first_query = app.db.next_id;
        // What `Panel::cancel` hands to its thread for the first query; the thread
        // may run only after that query ended and the next one began.
        let late = app
            .db
            .links
            .get(&format!("{}/{}", app.environment, first.name))
            .and_then(|link| link.cancel.clone())
            .expect("the first query connected");
        // The second query stays open after its first page: the worker keeps its
        // cursor, so the connection still runs it when the late cancel arrives.
        let endless =
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
        query(&mut app, &ctx, &first, endless);
        let open = |app: &App| {
            app.db
                .result
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .map(|output| (output.id, output.table.rows.len(), output.rest))
        };
        let second_query = app.db.next_id;
        assert_eq!(open(&app), Some((second_query, PAGE_ROWS, Rest::Open)));
        assert_eq!(late.cancel(first_query), Ok(()));
        // Had the cancel reached SQLite, the next step of the open cursor would fail.
        app.more_rows(PAGE_ROWS);
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.db.pending.is_some() {
            assert!(Instant::now() < deadline, "no answer to the next page");
            std::thread::sleep(Duration::from_millis(10));
            app.poll_database();
        }
        assert_eq!(
            open(&app),
            Some((second_query, 2 * PAGE_ROWS, Rest::Open)),
            "the cancel of the first query stopped the second one"
        );
        app.db.stop(&format!("{}/{}", app.environment, first.name));
    }

    /// PR #45 review: saving a source with an open result ends its worker, so the
    /// result must stop offering what only the worker can do.
    #[test]
    fn saving_a_source_closes_its_open_result() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let ctx = Context::default();
        let (mut app, first, _) = app_with_two_sources(temp.path(), &ctx);
        let endless =
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
        query(&mut app, &ctx, &first, endless);
        app.db.draft = first.clone();
        app.save_source(false, &ctx);
        let output = app
            .db
            .result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .expect("the result stays");
        assert_eq!(
            (output.rest, output.table.rows.len()),
            (Rest::Closed, PAGE_ROWS)
        );
    }

    /// A project with a `notes` table, two sources on its file, and a writer that sees
    /// whether a query of theirs still holds SQLite's read lock.
    fn locked_file(root: &Path, ctx: &Context) -> (App, Source, rusqlite::Connection) {
        let file = root.join("app.db");
        rusqlite::Connection::open(&file)
            .and_then(|db| db.execute_batch("CREATE TABLE notes (id INTEGER);"))
            .expect("database");
        let (app, first, _) = app_with_two_sources(root, ctx);
        let writer = rusqlite::Connection::open(&file).expect("writer");
        writer.busy_timeout(Duration::ZERO).expect("busy timeout");
        (app, first, writer)
    }

    /// Endless, and holding SQLite's read lock while it runs.
    const ENDLESS_COUNT: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n WHERE (SELECT count(*) FROM notes) >= 0";

    /// Saves the source and checks that no query of it holds the file any more.
    fn save_and_write(
        app: &mut App,
        ctx: &Context,
        source: &Source,
        writer: &rusqlite::Connection,
    ) {
        app.db.draft = source.clone();
        app.save_source(false, ctx);
        assert!(app.db.pending.is_none());
        writer
            .busy_timeout(Duration::from_secs(20))
            .expect("busy timeout");
        let written = writer.execute("INSERT INTO notes VALUES (1)", []);
        assert!(written.is_ok(), "the query still runs: {written:?}");
    }

    /// PR #45 review: saving a source while its query runs, before any page, must
    /// interrupt the query, as its worker reads commands only between pages.
    #[test]
    fn saving_a_source_interrupts_its_running_query() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let ctx = Context::default();
        let (mut app, first, writer) = locked_file(temp.path(), &ctx);
        app.start_query(&first, ENDLESS_COUNT, Purpose::Query(String::new()), &ctx);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !app.db.cancellable() {
            assert!(Instant::now() < deadline, "the worker never connected");
            std::thread::sleep(Duration::from_millis(10));
            app.poll_database();
        }
        save_and_write(&mut app, &ctx, &first, &writer);
    }

    /// PR #45 review: the same before the panel has read `Event::Connected`, once the
    /// query runs: the cancel handle is taken from the worker's events.
    #[test]
    fn saving_a_source_before_its_connection_is_known_interrupts_the_query() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let ctx = Context::default();
        let (mut app, first, writer) = locked_file(temp.path(), &ctx);
        app.start_query(&first, ENDLESS_COUNT, Purpose::Query(String::new()), &ctx);
        // No poll: the panel never hears of the connection. A write that finds the
        // file busy shows that the query runs.
        let deadline = Instant::now() + Duration::from_secs(20);
        while writer.execute("INSERT INTO notes VALUES (0)", []).is_ok() {
            assert!(Instant::now() < deadline, "the query never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.db.cancellable(), "the panel has no cancel handle");
        save_and_write(&mut app, &ctx, &first, &writer);
    }

    /// PR #45 review: saving a source right after the query was sent, while the worker
    /// may still be connecting, leaves nothing running.
    #[test]
    fn saving_a_source_while_it_connects_runs_nothing() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let ctx = Context::default();
        let (mut app, first, writer) = locked_file(temp.path(), &ctx);
        app.start_query(&first, ENDLESS_COUNT, Purpose::Query(String::new()), &ctx);
        save_and_write(&mut app, &ctx, &first, &writer);
    }

    /// PR #45 review: a query refused while a page loads must not relabel the result.
    #[test]
    fn a_refused_query_keeps_the_summary_of_the_result() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let ctx = Context::default();
        let (mut app, first, _) = app_with_two_sources(temp.path(), &ctx);
        let endless =
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
        query(&mut app, &ctx, &first, endless);
        app.more_rows(PAGE_ROWS);
        app.start_query(&first, "SELECT 2", Purpose::Query("other".into()), &ctx);
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.db.pending.is_some() {
            assert!(Instant::now() < deadline, "no answer to the next page");
            std::thread::sleep(Duration::from_millis(10));
            app.poll_database();
        }
        let summary = app
            .db
            .result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|output| output.summary.clone());
        assert_eq!(summary.as_deref(), Some(endless));
    }

    /// PR #45 review: an error shown in place of an open result closes its cursor.
    #[test]
    fn an_error_in_place_of_an_open_result_releases_its_lock() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let file = temp.path().join("app.db");
        rusqlite::Connection::open(&file)
            .and_then(|db| {
                db.execute_batch(
                    "CREATE TABLE items (id INTEGER);
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 501)
                     INSERT INTO items SELECT i FROM n;
                     CREATE TABLE notes (id INTEGER);",
                )
            })
            .expect("database");
        let ctx = Context::default();
        let (mut app, first, _) = app_with_two_sources(temp.path(), &ctx);
        query(&mut app, &ctx, &first, "SELECT id FROM items");
        app.db.show_error("no query".into());
        let writer = rusqlite::Connection::open(&file).expect("writer");
        writer
            .busy_timeout(Duration::from_secs(10))
            .expect("busy timeout");
        let written = writer.execute("INSERT INTO notes VALUES (1)", []);
        assert!(
            written.is_ok(),
            "the cursor still locks the file: {written:?}"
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
    fn table_names_are_quoted_for_each_dialect() {
        let name = |values: &[&str]| {
            TableName::from_row(values.iter().map(|v| Some((*v).to_owned())).collect())
                .expect("a name")
        };
        assert_eq!(
            name(&["public", "order items"]).quoted(Kind::Postgres),
            r#""public"."order items""#
        );
        // PR #45 review: a dot in the schema stays in the schema.
        let dotted = name(&["sales.eu", "orders"]);
        assert_eq!(dotted.quoted(Kind::Postgres), r#""sales.eu"."orders""#);
        assert_eq!(dotted.display(), "sales.eu.orders");
        assert_eq!(
            name(&["public", r#"we"ird"#]).quoted(Kind::Postgres),
            r#""public"."we""ird""#
        );
        assert_eq!(name(&["a`b"]).quoted(Kind::Mysql), "`a``b`");
        assert_eq!(name(&["items"]).quoted(Kind::Sqlite), r#""items""#);
        assert_eq!(TableName::from_row(vec![None]), None);
    }

    #[test]
    fn versions_are_shortened() {
        assert_eq!(
            short_version("16.2 (Debian 16.2-1.pgdg120+2)").as_deref(),
            Some("16.2")
        );
        assert_eq!(
            short_version("PostgreSQL 15.4, compiled by gcc").as_deref(),
            Some("15.4")
        );
        assert_eq!(short_version("8.0.36").as_deref(), Some("8.0.36"));
        assert_eq!(short_version(""), None);
    }

    #[test]
    fn sources_saved_before_encryption_settings_follow_pgsslmode() {
        let source: Source =
            serde_json::from_str(r#"{"name":"app","kind":"postgres"}"#).expect("source");
        assert_eq!(source.tls, None);
        assert_eq!(Tls::legacy(None, false), Ok(Tls::Prefer));
        assert_eq!(Tls::legacy(Some("allow"), false), Ok(Tls::Prefer));
        assert_eq!(Tls::legacy(Some("disable"), true), Ok(Tls::Disable));
        assert_eq!(Tls::legacy(Some("require"), false), Ok(Tls::Require));
        // PR #45 review: these checked the certificate against PGSSLROOTCERT or
        // ~/.postgresql/root.crt, which the driver does not read.
        assert!(Tls::legacy(Some("require"), true).is_err());
        assert!(Tls::legacy(Some("verify-ca"), false).is_err());
        assert!(Tls::legacy(Some("verify-full"), false).is_err());
        assert!(Tls::legacy(Some("unknown"), false).is_err());
        let saved = Source {
            tls: Some(Tls::Disable),
            ..source
        };
        assert_eq!(saved.encryption(), Ok(Tls::Disable), "a saved mode wins");
        let mysql = Source {
            kind: Kind::Mysql,
            tls: None,
            ..saved.clone()
        };
        assert_eq!(mysql.encryption(), Ok(Tls::Prefer));
        let json = serde_json::to_string(&Source {
            tls: Some(Tls::VerifyFull),
            ..saved
        })
        .expect("json");
        assert!(json.contains(r#""tls":"verify-full""#), "{json}");
    }

    #[test]
    fn sqlite_runs_through_the_panel_worker() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let source = Source {
            name: "local".into(),
            kind: Kind::Sqlite,
            path: "app.db".into(),
            ..Source::default()
        };
        let connection = open(&root, &source, None);
        assert!(connection.is_ok());
        let missing = Source {
            path: String::new(),
            ..source
        };
        assert!(open(&root, &missing, None).is_err());
    }
}
