//! Background schema reads for SQL completion. These own no result in the SQL dock.
use super::completion::{Context as SqlContext, Fetch, Schema};
use super::{Command, Event, Kind, Panel, Rest, Row, Source, TableName, Worker, plugin, worker};
use crate::{App, Document, Workspace, completion::Item};
use egui::Context;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

#[cfg(all(test, feature = "sqlite"))]
mod tests;

const ROW_LIMIT: usize = 5_000;
const RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Catalog {
    scope: Option<Scope>,
    schema: Schema,
    worker: Option<Worker>,
    pending: Option<Read>,
    failed: Option<(Fetch, Instant)>,
    request: Option<Request>,
    changed: bool,
}

#[derive(PartialEq)]
struct Scope {
    environment: String,
    source: Source,
    key: String,
}

impl Scope {
    fn new(environment: &str, source: Source) -> Self {
        Self {
            key: format!("{environment}/{}", source.name),
            environment: environment.to_owned(),
            source,
        }
    }
}

struct Read {
    id: u64,
    fetch: Fetch,
}

struct Request {
    path: PathBuf,
    changes: u64,
    cursor: usize,
    context: SqlContext,
}

impl Request {
    fn matches(&self, tab: &Document) -> bool {
        tab.relative == self.path
            && tab.changes == self.changes
            && tab.view.cursor == self.cursor
            && !tab.view.carets.is_multi()
    }
}

impl Catalog {
    pub(crate) fn dismiss(&mut self) {
        self.request = None;
    }

    pub(super) fn invalidate(&mut self, key: &str) {
        if self.scope.as_ref().is_some_and(|scope| scope.key == key) {
            self.clear_schema();
        }
    }

    pub(super) fn invalidate_engine(&mut self, kind: Kind) {
        if self
            .scope
            .as_ref()
            .is_some_and(|scope| scope.source.kind == kind)
        {
            self.clear_schema();
        }
    }

    fn clear_schema(&mut self) {
        self.schema = Schema::default();
        self.failed = None;
        self.pending = None;
        self.worker = None;
        self.changed = true;
    }

    pub(super) fn memory_read_id(&self, key: &str) -> Option<u64> {
        self.pending
            .as_ref()
            .filter(|_| {
                self.worker.is_none() && self.scope.as_ref().is_some_and(|scope| scope.key == key)
            })
            .map(|pending| pending.id)
    }

    pub(super) fn accepts_memory(&self, key: &str, event: &Event) -> bool {
        match event {
            Event::Page { id, .. } | Event::Failed { id, .. } => {
                self.memory_read_id(key) == Some(*id)
            }
            _ => false,
        }
    }

    pub(super) fn receive(&mut self, event: Event) {
        let rows = match event {
            Event::Page { rows, .. } => Some(rows),
            Event::Failed { .. } => None,
            _ => return,
        };
        self.finish(rows);
    }

    fn finish(&mut self, rows: Option<Vec<Row>>) {
        if let Some(read) = self.pending.take() {
            match (read.fetch, rows) {
                (Fetch::Tables, Some(rows)) => {
                    self.schema.tables =
                        Some(rows.into_iter().filter_map(TableName::from_row).collect());
                }
                (Fetch::Columns(table), Some(rows)) => {
                    self.schema.columns.insert(
                        table,
                        rows.into_iter()
                            .filter_map(|row| row.into_iter().next().flatten())
                            .collect(),
                    );
                }
                (fetch, None) => self.failed = Some((fetch, Instant::now())),
            }
            self.changed = true;
        }
    }

    fn poll(&mut self) {
        while let Some(worker) = &self.worker {
            match worker.events.try_recv() {
                Ok(event) if self.pending.is_some() => self.receive(event),
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.finish(None);
                }
            }
        }
    }

    fn next_fetch(&self) -> Option<Fetch> {
        if self.pending.is_some() {
            return None;
        }
        let fetch = self.request.as_ref()?.context.fetch(&self.schema)?;
        self.failed
            .as_ref()
            .is_none_or(|(failed, _)| *failed != fetch)
            .then_some(fetch)
    }
}

impl App {
    /// Ask the normal editor popup for local SQL suggestions, then look up any schema it needs.
    pub(crate) fn request_sql_completion(&mut self, ctx: &Context) -> bool {
        if self.active.is_none_or(|index| !sql_tab(&self.tabs[index])) {
            return false;
        }
        self.clear_completions();
        self.sync_sql_catalog();
        let Some(tab) = self.active.map(|index| &self.tabs[index]) else {
            return true;
        };
        let catalog = &mut self.db.catalog;
        let kind = catalog.scope.as_ref().map(|scope| scope.source.kind);
        if let Some(context) = SqlContext::at(&tab.text, tab.view.cursor, kind) {
            catalog.request = Some(Request {
                path: tab.relative.clone(),
                changes: tab.changes,
                cursor: tab.view.cursor,
                context,
            });
            if catalog
                .failed
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() >= RETRY_DELAY)
            {
                catalog.failed = None;
            }
            self.refresh_sql_suggestions();
            self.start_sql_catalog_read(ctx);
        }
        true
    }

    pub(crate) fn dismiss_sql_completion(&mut self) {
        self.db.catalog.dismiss();
    }

    pub(crate) fn poll_sql_catalog(&mut self, ctx: &Context) {
        if self.db.catalog.scope.is_none() && self.db.catalog.request.is_none() {
            return;
        }
        self.sync_sql_catalog();
        self.db.catalog.poll();
        if let Some(request) = &self.db.catalog.request
            && self
                .active
                .is_none_or(|index| !request.matches(&self.tabs[index]))
        {
            self.clear_completions();
        }
        if std::mem::take(&mut self.db.catalog.changed) {
            self.refresh_sql_suggestions();
        }
        self.start_sql_catalog_read(ctx);
    }

    pub(super) fn sync_sql_catalog(&mut self) {
        let source = self.selected_source_ref();
        let catalog = &self.db.catalog;
        let same = match (&catalog.scope, source) {
            (Some(scope), Some(source)) => {
                scope.source == *source && scope.environment == self.environment
            }
            (None, None) => true,
            _ => false,
        };
        if !same {
            let scope = source
                .cloned()
                .map(|source| Scope::new(&self.environment, source));
            if self.db.catalog.request.is_some() {
                self.clear_completions();
            }
            self.db.catalog = Catalog {
                scope,
                ..Catalog::default()
            };
        }
    }

    fn refresh_sql_suggestions(&mut self) {
        let catalog = &self.db.catalog;
        let Some(request) = &catalog.request else {
            return;
        };
        let items: Vec<_> = request
            .context
            .items(&catalog.schema)
            .into_iter()
            .map(Item::Local)
            .collect();
        let Some(view) = self.editor_view_mut() else {
            return;
        };
        let completions = &mut view.completion;
        let selected = completions
            .items
            .get(completions.index)
            .map(Item::presentation);
        let index = selected.and_then(|selected| {
            items
                .iter()
                .position(|item| item.presentation() == selected)
        });
        completions.index = index.unwrap_or(0);
        completions.scroll_to_selection = true;
        completions.items = items;
    }

    fn start_sql_catalog_read(&mut self, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(Workspace::root) else {
            return;
        };
        self.db.read_catalog(root, ctx);
    }
}

impl Panel {
    fn read_catalog(&mut self, root: &Path, ctx: &Context) {
        let Some(scope) = &self.catalog.scope else {
            return;
        };
        let source = &scope.source;
        let Some(fetch) = self
            .catalog
            .next_fetch()
            .filter(|_| self.engine_enabled(source.kind))
        else {
            return;
        };
        let native_memory = source.kind == Kind::Sqlite && source.path.trim() == ":memory:";
        let sender = if native_memory {
            // Metadata queued on this connection would otherwise end its open cursor.
            if self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.key == scope.key)
                || matches!(&self.result, Some(Ok(output)) if output.key == scope.key && output.rest == Rest::Open)
            {
                return;
            }
            let Some(link) = self
                .links
                .get(&scope.key)
                .filter(|link| link.cancel.is_some() && link.source == *source)
            else {
                return;
            };
            &link.worker.commands
        } else {
            let host = self.engines.host(source.kind);
            &self
                .catalog
                .worker
                .get_or_insert_with(|| {
                    let secret = super::stored_password(root, &scope.environment, &source.name);
                    let connect = catalog_connection(host.client(), root, source, secret);
                    let ctx = ctx.clone();
                    worker::spawn(connect, move || ctx.request_repaint())
                })
                .commands
        };
        self.next_id += 1;
        let id = self.next_id;
        let sent = sender.send(Command::Query {
            id,
            sql: fetch.sql(source.kind),
            want: ROW_LIMIT,
        });
        self.catalog.pending = Some(Read { id, fetch });
        if sent.is_err() {
            self.catalog.worker = None;
            self.catalog.finish(None);
        }
    }
}

fn sql_tab(tab: &Document) -> bool {
    tab.editable()
        && tab
            .relative
            .extension()
            .is_some_and(|extension| extension == "sql")
}

/// Reads the password of a source when a connection needs it.
pub(super) type Secret = Box<dyn Fn() -> Option<String> + Send>;

/// Opens a source to look at it. A `SQLite` file is not made or changed by that.
pub(super) fn catalog_connection(
    client: neruvik_plugin_host::Client,
    root: &Path,
    source: &Source,
    secret: Secret,
) -> worker::Connect {
    let root = root.to_path_buf();
    let source = source.clone();
    Box::new(move || {
        let (root, source) = if source.kind == Kind::Sqlite && source.path.trim() != ":memory:" {
            // The foreground connection can create a database. Completion must not.
            let path = source.path.trim();
            let mut uri = url::Url::from_file_path(root.join(path))
                .map_err(|()| "Invalid SQLite catalog path".to_owned())?;
            uri.query_pairs_mut().append_pair("mode", "ro");
            let sqlite = Source {
                path: uri.into(),
                ..source.clone()
            };
            (Path::new(""), sqlite)
        } else {
            (root.as_path(), source.clone())
        };
        plugin::open_session(
            &client,
            root,
            &source,
            true,
            &secret,
            plugin::SessionUse::Catalog,
        )
    })
}

impl Fetch {
    fn sql(&self, kind: Kind) -> String {
        let sql = match self {
            Self::Tables if kind == Kind::Sqlite => String::from(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT GLOB 'sqlite_*' \
                 UNION SELECT name FROM sqlite_temp_master WHERE type IN ('table', 'view') ORDER BY 1",
            ),
            Self::Tables => kind.tables().to_owned(),
            Self::Columns(table) => column_query(kind, table),
        };
        format!("{sql} LIMIT {ROW_LIMIT}")
    }
}

fn column_query(kind: Kind, table: &TableName) -> String {
    match kind {
        Kind::Postgres => {
            let name = hex(&table.name);
            let schema = hex(table.schema.as_deref().unwrap_or_default());
            format!(
                "SELECT column_name FROM information_schema.columns \
                     WHERE table_name = convert_from(decode('{name}', 'hex'), 'UTF8') \
                     AND table_schema = convert_from(decode('{schema}', 'hex'), 'UTF8') ORDER BY ordinal_position"
            )
        }
        Kind::Mysql => {
            let name = hex(&table.name);
            format!(
                "SELECT column_name FROM information_schema.columns WHERE table_schema = DATABASE() \
                     AND BINARY table_name = X'{name}' ORDER BY ordinal_position"
            )
        }
        Kind::Sqlite => {
            let name = table.name.replace('\'', "''");
            format!("SELECT name FROM pragma_table_xinfo('{name}') WHERE hidden != 1 ORDER BY cid")
        }
    }
}

pub(super) fn hex(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}
