use crate::button::ActionButton;
use crate::drop_down::DropDown;
use crate::empty_state::EmptyState;
use crate::list_row::ListRow;
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use neruvik_database::driver;
#[cfg(all(test, feature = "sqlite"))]
use neruvik_database::open;
#[cfg(all(test, feature = "sqlite"))]
use neruvik_database::sqlite;
pub use neruvik_database::{Kind, Source, Tls};
mod catalog;
mod completion;
mod csv;
mod mysql_workspace;
pub(super) mod plugin;
mod result;
mod worker;

use super::{
    App, BTreeMap, Context, Dock, Frame, Instant, Path, RichText, Sidebar, TryRecvError, Ui,
    caption, credentials, fs, pal, workspace,
};
use csv::Fate;
use driver::Row;
use result::{Output, Rest};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use worker::{Cancel, Command, Event, Worker};

/// Rows read per page of a result.
const PAGE_ROWS: usize = 500;
/// The most rows the result grid holds; the CSV export writes the whole result.
const MAX_ROWS: usize = 100_000;
/// The most table names listed for one source.
const LISTED_TABLES: usize = 10_000;
const DIR: &str = ".neruvik/sql";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
}

/// A table from a source's listing; PostgreSQL lists its schema in a column of its own.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
        let name = quote_identifier(&self.name, kind);
        match &self.schema {
            Some(schema) => format!("{}.{name}", quote_identifier(schema, kind)),
            None => name,
        }
    }
}

fn quote_identifier(name: &str, kind: Kind) -> String {
    let mark = if kind == Kind::Mysql { '`' } else { '"' };
    let doubled = name.replace(mark, &format!("{mark}{mark}"));
    format!("{mark}{doubled}{mark}")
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
    stop: Option<Arc<Fate>>,
    changes_schema: bool,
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
            changes_schema: false,
        }
    }
}

/// What a background thread of the panel reports about request `id` of a source.
enum Notice {
    /// The cancel request did not reach the server.
    CancelFailed(String),
    /// A worker's shutdown could not stop its statement.
    Shutdown(worker::Shutdown),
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
    engines: plugin::Hosts,
    versions: BTreeMap<String, String>,
    draft: Source,
    secret: String,
    message: String,
    catalog: catalog::Catalog,
    mysql: mysql_workspace::View,
}

impl Panel {
    /// Whether a query runs, or one gave rows or an error.
    pub(crate) fn has_result(&self) -> bool {
        self.result.is_some() || self.pending.is_some()
    }

    /// The host of an engine, to see what its worker does.
    pub(super) fn engine_host(&self, kind: Kind) -> &neruvik_plugin_host::Host {
        self.engines.host(kind)
    }

    /// Ends the connections of an engine. Its worker starts again with the next one.
    pub(super) fn restart_engine(&mut self, kind: Kind) {
        self.unlink_engine(kind);
        self.engines.host_mut(kind).restart();
    }

    fn engine_enabled(&self, kind: Kind) -> bool {
        self.engines.host(kind).status() != neruvik_plugin_host::Status::Disabled
    }

    /// Starts the panel over for another project. Workers of the old panel shut down as
    /// it is dropped and may report a failed shutdown afterwards, so the new panel
    /// keeps the channel those reports go to.
    pub fn reset(&mut self) {
        let mut next = Self::default();
        std::mem::swap(&mut self.notices, &mut next.notices);
        let old = std::mem::replace(self, next);
        std::thread::spawn(move || drop(old));
    }
}

impl Drop for Panel {
    /// Closing or switching the project stops the export the panel writes on a thread
    /// of its own; each link's worker interrupts its statement as it is dropped.
    fn drop(&mut self) {
        if let Some(stop) = self
            .pending
            .as_ref()
            .and_then(|pending| pending.stop.as_ref())
        {
            stop.cancel();
        }
    }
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
            self.unlink(key);
        }
        self.links.entry(key.to_owned()).or_insert_with(|| {
            let (root, environment, settings) =
                (root.to_path_buf(), environment.to_owned(), source.clone());
            let host = self.engines.host(source.kind);
            let enabled = host.status() != neruvik_plugin_host::Status::Disabled;
            let client = host.client();
            let connect = Box::new(move || {
                plugin::open(&client, &root, &settings, enabled, || {
                    password(&root, &environment, &settings.name)
                })
            });
            let wake = ctx.clone();
            let worker = worker::spawn(connect, move || wake.request_repaint());
            Self::attach(&self.notices.sender, key, source, worker, ctx)
        })
    }

    #[cfg(feature = "marketplace")]
    pub(super) fn replace_engine(
        &mut self,
        kind: Kind,
        host: neruvik_plugin_host::Host,
    ) -> neruvik_plugin_host::Host {
        self.unlink_engine(kind);
        self.engines.replace(kind, host)
    }

    #[cfg(feature = "marketplace")]
    pub(super) fn enable_engine(&mut self, kind: Kind, enabled: bool) {
        if self.engine_enabled(kind) != enabled {
            self.unlink_engine(kind);
            self.engines.host_mut(kind).set_enabled(enabled);
        }
    }

    fn unlink_engine(&mut self, kind: Kind) {
        self.catalog.invalidate_engine(kind);
        let keys: Vec<_> = self
            .links
            .iter()
            .filter(|(_, link)| link.source.kind == kind)
            .map(|(key, link)| (key.clone(), link.source.name.clone()))
            .collect();
        for (key, name) in keys {
            self.unlink(&key);
            self.versions.remove(&name);
            self.tables.remove(&name);
        }
    }

    /// Wraps a worker in its link. The worker is gone when a shutdown fails to
    /// interrupt its statement: the panel hears of it through its notices, as no
    /// request is left to show it.
    fn attach(
        notices: &Sender<Report>,
        key: &str,
        source: &Source,
        worker: Worker,
        ctx: &Context,
    ) -> Link {
        let (notices, ctx, key) = (notices.clone(), ctx.clone(), key.to_owned());
        worker.on_shutdown_failure(move |failure| {
            notify(&notices, &ctx, key.clone(), 0, Notice::Shutdown(failure));
        });
        Link {
            source: source.clone(),
            worker,
            cancel: None,
        }
    }

    /// Ends the worker of a source and what waits for it. Dropping the worker shuts it
    /// down: it starts no query, one that is still connecting included, and the
    /// statement it runs is interrupted off this thread. Its open result keeps the rows
    /// read so far, but no more can be read or exported.
    fn unlink(&mut self, key: &str) {
        self.catalog.invalidate(key);
        if let Some(pending) = self.pending.take_if(|pending| pending.key == key)
            && let Some(stop) = &pending.stop
        {
            stop.cancel();
        }
        self.links.remove(key);
        if let Some(Ok(output)) = &mut self.result
            && output.key == key
            && output.rest == Rest::Open
        {
            output.close(
                Some(t!("database.result.connection_closed").into_owned()),
                false,
            );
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
                Notice::Shutdown(failure) => {
                    self.message = match failure {
                        worker::Shutdown::NotSent(error) => {
                            t!("database.error.cancel_request", error = error).into_owned()
                        }
                        worker::Shutdown::Unconfirmed => {
                            t!("database.error.shutdown_incomplete").into_owned()
                        }
                    };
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
        if self.catalog.accepts_memory(key, &event) {
            self.catalog.receive(event);
            return;
        }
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
                self.refresh_catalog_after(&pending);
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
                        output.changes_schema = pending.changes_schema && !last;
                        self.result = Some(Ok(output));
                    }
                    Wait::Page | Wait::Export => {
                        if let Some(output) = self.output(id) {
                            output.table.rows.extend(rows);
                            output.rest = rest;
                            output.changes_schema &= !last;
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
                self.refresh_catalog_after(&pending);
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
                if let Some(pending) = self.answered(key, id) {
                    self.refresh_catalog_after(&pending);
                }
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

    fn refresh_catalog_after(&mut self, pending: &Pending) {
        if pending.changes_schema
            || self
                .output(pending.id)
                .is_some_and(|result| result.changes_schema)
        {
            self.catalog.invalidate(&pending.key);
        }
    }

    /// Shows an error in place of the result, closing an open one first so that its
    /// cursor does not keep holding the connection.
    fn show_error(&mut self, error: String) {
        if let Some(Ok(output)) = &self.result
            && output.rest == Rest::Open
        {
            self.stop(&output.key);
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
            stop.cancel();
        }
        if let Some(cancel) = self
            .links
            .get(&pending.key)
            .and_then(|link| link.cancel.clone())
        {
            let (key, id) = (pending.key.clone(), pending.id);
            let (notices, ctx) = (self.notices.sender.clone(), ctx.clone());
            std::thread::spawn(move || {
                if let Err(error) = cancel.cancel(id) {
                    notify(&notices, &ctx, key, id, Notice::CancelFailed(error));
                }
            });
        }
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

    fn selected_source_ref(&self) -> Option<&Source> {
        let sources = self
            .workspace
            .as_ref()?
            .settings
            .databases
            .get(&self.environment)?;
        sources
            .iter()
            .find(|source| Some(&source.name) == self.db.selected.as_ref())
            .or_else(|| sources.first())
    }

    fn selected_source(&self) -> Option<Source> {
        self.selected_source_ref().cloned()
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
            self.db.unlink(&key);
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
        if let Some(Ok(output)) = &mut self.db.result
            && output.rest == Rest::Open
            && (output.key == key || replaces)
        {
            if output.key != key
                && let Some(link) = self.db.links.get(&output.key)
            {
                let _ = link.worker.commands.send(Command::Stop);
            }
            output.close(Some(t!("database.result.replaced").into_owned()), false);
        }
        let changes_schema = match purpose {
            Purpose::Query(_) => completion::changes_schema(sql, source.kind),
            Purpose::Tables(_) => true,
        };
        let mut pending = Pending::new(key, id, Wait::Query(purpose));
        pending.changes_schema = changes_schema;
        self.db.pending = Some(pending);
    }

    pub(super) fn execute_sql_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if tab.relative.extension().and_then(|ext| ext.to_str()) != Some("sql") {
            return;
        }
        let selection = self.selected_text(ctx);
        let sql = selection.unwrap_or_else(|| statement_at(&tab.text, tab.view.cursor));
        self.panels.show(Dock::Sql);
        if sql.trim().is_empty() {
            self.db
                .show_error(t!("database.error.no_query").into_owned());
            return;
        }
        let Some(source) = self.selected_source() else {
            let error = t!("database.error.no_source", environment = self.environment);
            self.db.show_error(error.into_owned());
            self.panels.show(Sidebar::Databases);
            return;
        };
        if !self.db.engine_enabled(source.kind) {
            self.db.show_error(
                t!(
                    "database.error.engine_disabled",
                    driver = source.kind.title()
                )
                .into_owned(),
            );
            return;
        }
        if source.kind == Kind::Mysql && source.read_only {
            self.mysql_console_read(&source, sql, ctx);
            return;
        }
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
                        if let Some(id) = self.db.catalog.memory_read_id(key) {
                            events.push((
                                key.clone(),
                                Event::Failed {
                                    id,
                                    error: t!("database.error.no_result").into_owned(),
                                },
                            ));
                        }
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
                self.panels.show(Dock::Sql);
            }
        }
    }

    pub(super) fn sql_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let sources = self.database_sources();
        let selected = self.selected_source();
        let can_run = selected
            .as_ref()
            .is_none_or(|source| self.db.engine_enabled(source.kind));
        let (mut run, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            ui.label(format!("SQL · {}", self.environment));
            let usable = sources
                .iter()
                .filter(|source| self.db.engine_enabled(source.kind));
            let options = usable.map(|source| (Some(source.name.clone()), &source.name));
            let list = DropDown::new(t!("database.sql.source"), options)
                .hint(t!("database.sql.no_source"))
                .toolbar();
            let list = match selected {
                Some(source) => list.shown(source.name),
                None => list,
            };
            list.show(ui, &mut self.db.selected);
            run = ui
                .add_enabled(
                    can_run && self.db.pending.is_none(),
                    ActionButton::primary(t!("database.sql.run")).toolbar(),
                )
                .on_hover_text(t!("database.sql.run.tooltip"))
                .clicked();
            if self.db.pending.is_some() {
                ui.spinner();
                cancel = ui
                    .add_enabled(
                        self.db.cancellable(),
                        ActionButton::secondary(t!("database.result.cancel")).toolbar(),
                    )
                    .on_hover_text(t!("database.result.cancel.tooltip"))
                    .clicked();
            }
        });
        self.sync_sql_catalog();
        if run {
            self.execute_sql_tab(ctx);
        }
        if cancel {
            self.db.cancel(ctx);
        }
    }

    pub(super) fn database_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.spacing_mut().item_spacing.y = 2.0;
        let sources = self.database_sources();
        let mut action = None;
        let mut elastic = false;
        Frame::new().inner_margin(12.0).show(ui, |ui| {
            if self.preferences.elasticsearch_enabled {
                let button = ActionButton::secondary(t!("database.panel.elasticsearch")).toolbar();
                elastic = ui.add(button).clicked();
                ui.add_space(8.0);
            }
            ui.label(
                RichText::new(t!(
                    "database.panel.environment",
                    environment = self.environment
                ))
                .size(text::SMALL)
                .color(pal().muted),
            );
            ui.add_space(6.0);
            if sources.is_empty() {
                EmptyState::new(MenuIcon::Layers, t!("database.panel.no_sources"))
                    .inline()
                    .show(ui);
            }
            for source in &sources {
                if let Some(clicked) = self.db.source_row(ui, source) {
                    action = Some(clicked);
                }
            }
            ui.add_space(8.0);
            if !self.db.message.is_empty() {
                Message::warning(&self.db.message).show(ui);
                ui.add_space(8.0);
            }
            if ui
                .add(ActionButton::secondary(t!("database.panel.new_file")).toolbar())
                .clicked()
            {
                action = Some(Action::NewFile);
            }
            ui.separator();
            caption(ui, &t!("database.panel.source_caption"));
            self.db.source_form(ui);
            ui.horizontal(|ui| {
                if ui
                    .add(ActionButton::primary(t!("database.panel.save_source")).toolbar())
                    .clicked()
                {
                    action = Some(Action::Save);
                }
                if sources.iter().any(|s| s.name == self.db.draft.name)
                    && ui
                        .add(ActionButton::secondary(t!("database.panel.remove")).toolbar())
                        .clicked()
                {
                    action = Some(Action::Remove);
                }
            });
            ui.label(
                RichText::new(t!("database.panel.note"))
                    .size(text::CAPTION)
                    .color(pal().muted),
            );
        });
        if elastic {
            self.open_elastic_workspace(ctx);
        }
        match action {
            Some(Action::Tables(source)) if source.kind == Kind::Mysql => {
                self.open_mysql_workspace(&source, ctx);
            }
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
            Some(Action::Save) => self.save_source(false),
            Some(Action::Remove) => self.save_source(true),
            Some(Action::NewFile) => self.new_sql_file(),
            None => {}
        }
    }

    fn save_source(&mut self, remove: bool) {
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
            self.db.unlink(&key);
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

/// The room for the labels of the form beside its fields.
const LABELS: f32 = 84.0;

impl Panel {
    /// A data source with its kind and version, and its tables once listed.
    fn source_row(&self, ui: &mut Ui, source: &Source) -> Option<Action> {
        let mut action = None;
        let enabled = self.engine_enabled(source.kind);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(enabled, ActionButton::quiet(&source.name).row())
                .on_hover_text(t!("database.source.tables.tooltip"))
                .clicked()
            {
                action = Some(Action::Tables(source.clone()));
            }
            let kind = match (enabled, self.versions.get(&source.name)) {
                (false, _) => t!(
                    "database.error.engine_disabled",
                    driver = source.kind.title()
                )
                .into_owned(),
                (true, Some(version)) => format!("{} {version}", source.kind.title()),
                (true, None) => source.kind.title().to_owned(),
            };
            ui.label(RichText::new(kind).size(text::SMALL).color(pal().muted));
            if ui
                .add(ActionButton::secondary(t!("database.source.edit")).row())
                .clicked()
            {
                action = Some(Action::Edit(source.clone()));
            }
        });
        for table in self
            .tables
            .get(&source.name)
            .filter(|_| enabled)
            .into_iter()
            .flatten()
        {
            let font = egui::FontId::monospace(text::SMALL);
            let row = ListRow::new().line(ui, &table.display(), font, 24.0);
            let row = row.on_hover_text(t!("database.source.preview.tooltip"));
            if row.clicked() {
                action = Some(Action::Preview(source.clone(), table.clone()));
            }
        }
        action
    }

    /// The fields of the source being edited: a file for SQLite, a server otherwise.
    fn source_form(&mut self, ui: &mut Ui) {
        let engines = &self.engines;
        let draft = &mut self.draft;
        // In a narrow panel the fields are as wide as the room beside their labels.
        let width = (ui.available_width() - LABELS).clamp(80.0, 280.0);
        egui::Grid::new("db-form")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label(t!("database.form.name"));
                ui.add(TextField::new(&mut draft.name).width(width));
                ui.end_row();
                ui.label(t!("database.form.kind"));
                let kinds = [Kind::Postgres, Kind::Mysql, Kind::Sqlite];
                let kinds = kinds.into_iter().filter(|kind| {
                    let status = || engines.host(*kind).status();
                    *kind == draft.kind || status() != neruvik_plugin_host::Status::Disabled
                });
                DropDown::new(
                    t!("database.form.kind"),
                    kinds.map(|kind| (kind, kind.title())),
                )
                .width(width)
                .show(ui, &mut draft.kind);
                ui.end_row();
                if draft.kind == Kind::Sqlite {
                    ui.label(t!("database.form.file"));
                    ui.add(
                        TextField::new(&mut draft.path)
                            .width(width)
                            .hint("data/app.db"),
                    );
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
                    ui.add(TextField::new(value).width(width).hint(hint));
                    ui.end_row();
                }
                ui.label(t!("database.form.tls"));
                // Saving the form keeps the mode shown, so it no longer depends on the
                // environment.
                let mut tls = draft.encryption();
                DropDown::new(
                    t!("database.form.tls"),
                    Tls::ALL.map(|mode| (mode, mode.title())),
                )
                .width(width)
                .show(ui, &mut tls);
                draft.tls = Some(tls);
                ui.end_row();
                ui.label(t!("database.form.password"));
                ui.add(
                    TextField::new(&mut self.secret)
                        .width(width)
                        .secret(true)
                        .hint(t!("database.form.password.hint")),
                );
                ui.end_row();
            });
    }
}

#[cfg(all(test, feature = "sqlite"))]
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

    #[test]
    fn native_sqlite_keeps_a_transaction_with_its_source() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = Context::default();
        let (mut app, first, second) = app_with_two_sources(temp.path(), &ctx);
        query(&mut app, &ctx, &first, "CREATE TABLE items (value TEXT)");
        query(
            &mut app,
            &ctx,
            &first,
            "BEGIN; INSERT INTO items VALUES ('private')",
        );
        let read = |app: &mut App, source: &Source| {
            query(app, &ctx, source, "SELECT value FROM items");
            app.db
                .result
                .as_ref()
                .expect("query ended")
                .as_ref()
                .expect("query succeeded")
                .table
                .rows
                .clone()
        };
        assert_eq!(read(&mut app, &first), vec![vec![Some("private".into())]]);
        assert_eq!(read(&mut app, &second), Vec::<driver::Row>::new());
        query(&mut app, &ctx, &first, "ROLLBACK");
        assert_eq!(read(&mut app, &first), Vec::<driver::Row>::new());
        Ok(())
    }

    /// PR #45 review: a worker dropped by a project reset, whose statement the server
    /// keeps running however often it is asked to stop, is reported by the new panel.
    #[test]
    fn an_unconfirmed_shutdown_is_reported_after_a_project_reset() {
        let (worker, _cancels, token, stopped) = worker::tests::stubborn(usize::MAX, false);
        let mut panel = Panel::default();
        let link = Panel::attach(
            &panel.notices.sender,
            "source",
            &Source::default(),
            worker,
            &Context::default(),
        );
        panel.links.insert("source".into(), link);
        panel.reset();
        let started = std::time::Instant::now();
        while panel.message.is_empty() && started.elapsed() < Duration::from_secs(10) {
            assert!(panel.take_notices().is_empty());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(panel.message, t!("database.error.shutdown_incomplete"));
        // Let the statement end, which releases what its connection held.
        stopped.store(true, std::sync::atomic::Ordering::SeqCst);
        let started = std::time::Instant::now();
        while Arc::strong_count(&token) > 1 && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(Arc::strong_count(&token), 1, "the statement ended");
    }

    /// PR #45 review: a shutdown that fails after the project was reset still reaches
    /// the user, through the panel that replaced the old one.
    #[test]
    fn a_shutdown_failure_survives_a_project_reset() {
        let mut panel = Panel::default();
        let sender = panel.notices.sender.clone();
        panel.reset();
        let report = (
            "source".to_owned(),
            0,
            Notice::Shutdown(worker::Shutdown::NotSent("no answer".into())),
        );
        assert!(sender.send(report).is_ok());
        assert!(panel.take_notices().is_empty());
        assert!(panel.message.contains("no answer"), "{}", panel.message);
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
        app.save_source(false);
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

    /// PR #45 review: saving a source while its query runs, before any page, must
    /// interrupt the query, as its worker reads commands only between pages.
    #[test]
    fn saving_a_source_interrupts_its_running_query() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let file = temp.path().join("app.db");
        rusqlite::Connection::open(&file)
            .and_then(|db| db.execute_batch("CREATE TABLE notes (id INTEGER);"))
            .expect("database");
        let ctx = Context::default();
        let (mut app, first, _) = app_with_two_sources(temp.path(), &ctx);
        // Endless, and holding SQLite's read lock while it runs.
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n WHERE (SELECT count(*) FROM notes) >= 0";
        app.start_query(&first, endless, Purpose::Query(String::new()), &ctx);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !app.db.cancellable() {
            assert!(Instant::now() < deadline, "the worker never connected");
            std::thread::sleep(Duration::from_millis(10));
            app.poll_database();
        }
        app.db.draft = first.clone();
        app.save_source(false);
        assert!(app.db.pending.is_none());
        let writer = rusqlite::Connection::open(&file).expect("writer");
        writer
            .busy_timeout(Duration::from_secs(20))
            .expect("busy timeout");
        let written = writer.execute("INSERT INTO notes VALUES (1)", []);
        assert!(written.is_ok(), "the query still runs: {written:?}");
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
        use neruvik_database::short_version;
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
        assert_eq!(Tls::from_pgsslmode(None), Tls::Prefer);
        assert_eq!(Tls::from_pgsslmode(Some("verify-full")), Tls::VerifyFull);
        assert_eq!(Tls::from_pgsslmode(Some("verify-ca")), Tls::VerifyFull);
        assert_eq!(Tls::from_pgsslmode(Some("require")), Tls::Require);
        assert_eq!(Tls::from_pgsslmode(Some("disable")), Tls::Disable);
        assert_eq!(Tls::from_pgsslmode(Some("allow")), Tls::Prefer);
        let saved = Source {
            tls: Some(Tls::Disable),
            ..source
        };
        assert_eq!(saved.encryption(), Tls::Disable, "a saved mode wins");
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
        let connection = open(&root, &source, || None);
        assert!(connection.is_ok());
        let missing = Source {
            path: String::new(),
            ..source
        };
        assert!(open(&root, &missing, || None).is_err());
    }
}

#[cfg(all(
    test,
    not(any(feature = "sqlite", feature = "postgres", feature = "mysql"))
))]
mod disabled_tests {
    use super::*;

    #[test]
    fn disabled_drivers_preserve_settings_and_refuse_connections() {
        for kind in [Kind::Sqlite, Kind::Postgres, Kind::Mysql] {
            let source = Source {
                kind,
                host: "localhost".to_owned(),
                ..Source::default()
            };
            let saved = serde_json::to_string(&source).expect("settings");
            assert_eq!(
                serde_json::from_str::<Source>(&saved).expect("restore"),
                source
            );
            let host = plugin::bundled(kind);
            let error = plugin::open(&host.client(), Path::new("."), &source, false, || {
                panic!("disabled drivers must not read secrets")
            })
            .err()
            .expect("disabled");
            assert!(error.contains(kind.title()), "{error}");
        }
    }
}
