use crate::button::ActionButton;
use crate::drop_down::DropDown;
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
mod form;
mod grid;
mod panel;
pub(super) mod plugin;
mod result;
mod statement;
mod table_page;
mod tree;
mod worker;

use super::{
    App, BTreeMap, Context, Dock, Instant, Path, Sidebar, TryRecvError, Ui, credentials, fs,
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

const SERVICE: &str = "Neruvik Database";
/// The service name of passwords saved before the rename.
const LEGACY_SERVICE: &str = "Kern Database";

fn account(root: &Path, environment: &str, name: &str) -> String {
    format!("{}::{environment}::{name}", root.display())
}

fn entry(root: &Path, environment: &str, name: &str) -> Result<keyring::Entry, String> {
    credentials::entry(SERVICE, &account(root, environment, name))
}

/// Reads the saved password of a source when it is called.
fn stored_password(root: &Path, environment: &str, name: &str) -> catalog::Secret {
    let (root, environment, name) = (root.to_path_buf(), environment.to_owned(), name.to_owned());
    Box::new(move || password(&root, &environment, &name))
}

fn password(root: &Path, environment: &str, name: &str) -> Option<String> {
    credentials::password(SERVICE, LEGACY_SERVICE, &account(root, environment, name)).ok()
}

/// What the interface waits for from a worker.
enum Wait {
    /// A query whose result the dock shows under this summary: the source and the
    /// first line of the SQL.
    Query(String),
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
    /// The table of the tree whose rows were asked for.
    table: Option<TableName>,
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
            table: None,
        }
    }
}

/// What a background thread of the panel reports about request `id` of a source.
enum Notice {
    /// The cancel request did not reach the server.
    CancelFailed(String),
    /// A worker's shutdown could not stop its statement.
    Shutdown(worker::Shutdown),
    /// The rows of a query in a session that can only read, and whether some are missing.
    Read(Result<(Table, bool), String>),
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
    tree: BTreeMap<String, tree::Branch>,
    search: String,
    notices: Notices,
    engines: plugin::Hosts,
    versions: BTreeMap<String, String>,
    form: Option<form::Form>,
    /// The source that a question about removing is open for.
    removing: Option<String>,
    message: String,
    catalog: catalog::Catalog,
    /// The tables that are open in tabs.
    tables: BTreeMap<u64, table_page::Page>,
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
        }
        self.forget_branches(|_, source| source.kind == kind);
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
        self.forget_branches(|branch, _| branch == key);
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
                Notice::Read(Err(error)) => events.push((key, Event::Failed { id, error })),
                Notice::Read(Ok((table, cut))) => {
                    let page = Event::Page {
                        id,
                        columns: table.columns,
                        rows: table.rows,
                        last: !cut,
                    };
                    events.push((key.clone(), page));
                    if cut {
                        let error = t!("database.result.cut").into_owned();
                        events.push((key, Event::Failed { id, error }));
                    }
                }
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
        if self.answers_tree(key, &event) {
            self.receive_tree(key, event);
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
                    Wait::Query(summary) => {
                        let table = Table { columns, rows };
                        let elapsed = pending.started.elapsed();
                        let mut output = Output::new(key, id, table, rest, elapsed);
                        output.summary = summary;
                        output.from = pending.table;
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
                    Wait::Query(_) => self.result = Some(Err(error)),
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
            if let Some(branch) = self.tree.get_mut(&pending.key) {
                branch.refresh();
            }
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

    fn start_query(&mut self, source: &Source, sql: &str, summary: String, ctx: &Context) {
        if self.db.pending.is_some() {
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let key = format!("{}/{}", self.environment, source.name);
        self.db.next_id += 1;
        let id = self.db.next_id;
        let command = || Command::Query {
            id,
            sql: sql.to_owned(),
            want: PAGE_ROWS,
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
        if let Some(Ok(output)) = &mut self.db.result
            && output.rest == Rest::Open
        {
            if output.key != key
                && let Some(link) = self.db.links.get(&output.key)
            {
                let _ = link.worker.commands.send(Command::Stop);
            }
            output.close(Some(t!("database.result.replaced").into_owned()), false);
        }
        let mut pending = Pending::new(key, id, Wait::Query(summary));
        pending.changes_schema = completion::changes_schema(sql, source.kind);
        self.db.pending = Some(pending);
    }

    pub(super) fn execute_sql_tab(&mut self, ctx: &Context) {
        self.run_sql_tab(false, ctx);
    }

    /// Runs what is selected or under the cursor, or asks how the server would do it.
    fn run_sql_tab(&mut self, plan: bool, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if tab.relative.extension().and_then(|ext| ext.to_str()) != Some("sql") {
            return;
        }
        let kind = self.selected_source_ref().map(|source| source.kind);
        let selection = self.selected_text(ctx);
        let mut sql =
            selection.unwrap_or_else(|| statement::statement_at(&tab.text, tab.view.cursor, kind));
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
        let first = sql.trim().lines().next().unwrap_or_default();
        let mut summary = format!("{} \u{b7} {first}", source.name);
        if plan {
            let Some(ask) = statement::plan(&sql, source.kind) else {
                self.db
                    .show_error(t!("database.error.no_plan").into_owned());
                return;
            };
            summary = t!("database.result.plan", query = summary).into_owned();
            sql = ask;
        }
        if source.kind == Kind::Mysql && source.read_only {
            self.read_only_query(&source, sql, summary, ctx);
            return;
        }
        self.start_query(&source, &sql, summary, ctx);
    }

    /// Shows the rows of a table.
    fn preview_table(&mut self, source: &Source, table: &TableName, ctx: &Context) {
        if self.db.pending.is_some() {
            return;
        }
        let summary = format!("{} \u{b7} {}", source.name, table.display());
        let sql = format!("SELECT * FROM {}", table.quoted(source.kind));
        self.start_query(source, &sql, summary, ctx);
        if let Some(pending) = &mut self.db.pending {
            pending.table = Some(table.clone());
        }
    }

    /// The lines of the statement that would run, counted from zero.
    pub(super) fn sql_lines(&self, index: usize) -> Option<std::ops::RangeInclusive<usize>> {
        /// A longer file is not looked through in every frame.
        const LONGEST: usize = 200_000;
        let tab = self.tabs.get(index)?;
        let sql = tab.relative.extension().is_some_and(|ext| ext == "sql");
        if !sql || tab.text.len() > LONGEST {
            return None;
        }
        let kind = self.selected_source_ref().map(|source| source.kind);
        let range = statement::range_at(&tab.text, tab.view.cursor, kind)?;
        let lines = |text: &str| text.bytes().filter(|byte| *byte == b'\n').count();
        let first = lines(&tab.text[..range.start]);
        Some(first..=first + lines(&tab.text[range]))
    }

    pub(super) fn poll_database(&mut self) {
        self.db.poll_tree();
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
            let query = matches!(event, Event::Page { .. } | Event::Failed { .. })
                && self
                    .db
                    .pending
                    .as_ref()
                    .is_some_and(|pending| matches!(pending.wait, Wait::Query(_)));
            self.db.receive(&key, event);
            if query && self.db.pending.is_none() {
                self.panels.show(Dock::Sql);
            }
        }
    }

    pub(super) fn sql_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let sources = self.database_sources();
        let selected = self.selected_source();
        let ready = self.db.pending.is_none()
            && selected
                .as_ref()
                .is_none_or(|source| self.db.engine_enabled(source.kind));
        let (mut run, mut plan, mut cancel) = (false, false, false);
        ui.horizontal(|ui| {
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
            let button = ActionButton::primary(t!("database.sql.run"))
                .icon(MenuIcon::Play)
                .toolbar()
                .enabled(ready);
            let hint = t!("database.sql.run.tooltip");
            let keys = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);
            run = crate::tooltip::tooltip(ui.add(button), &hint, Some(keys)).clicked();
            let button = ActionButton::quiet(t!("database.sql.plan"))
                .toolbar()
                .enabled(ready);
            plan = ui
                .add(button)
                .on_hover_text(t!("database.sql.plan.tooltip"))
                .clicked();
            if self.db.pending.is_some() {
                ui.spinner();
                let button = ActionButton::secondary(t!("database.result.cancel"))
                    .toolbar()
                    .enabled(self.db.cancellable());
                cancel = ui
                    .add(button)
                    .on_hover_text(t!("database.result.cancel.tooltip"))
                    .clicked();
            }
        });
        self.sync_sql_catalog();
        if run || plan {
            self.run_sql_tab(plan, ctx);
        }
        if cancel {
            self.db.cancel(ctx);
        }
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
        app.start_query(source, sql, sql.to_owned(), ctx);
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
        app.save_source(&form::Form::edit(&first)).expect("saved");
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
        app.start_query(&first, endless, String::new(), &ctx);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !app.db.cancellable() {
            assert!(Instant::now() < deadline, "the worker never connected");
            std::thread::sleep(Duration::from_millis(10));
            app.poll_database();
        }
        app.save_source(&form::Form::edit(&first)).expect("saved");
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
        app.start_query(&first, "SELECT 2", "other".into(), &ctx);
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
