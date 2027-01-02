//! What the tree of sources knows: the tables and views of each source, and their columns. They
//! are read on a connection of their own, so that they never end an open result.

use super::catalog::{catalog_connection, hex};
use super::{Command, Event, Kind, Panel, Rest, Source, TableName, Worker, worker};
use egui::Context;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::mpsc::TryRecvError;

/// The most tables listed for one source, and columns for one table.
pub(super) const LISTED: usize = 10_000;

/// A table or a view.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Object {
    pub(super) name: TableName,
    pub(super) view: bool,
    /// About how many rows it has, when the server keeps count.
    pub(super) rows: Option<u64>,
}

impl Object {
    /// Its name in the tree. The schema that everything is in at first goes without saying.
    pub(super) fn shown(&self) -> String {
        match &self.name.schema {
            Some(schema) if schema == "public" => self.name.name.clone(),
            _ => self.name.display(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Field {
    pub(super) name: String,
    pub(super) kind: String,
    pub(super) key: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Fetch {
    Objects,
    Fields(TableName),
}

/// A source in the tree.
#[derive(Default)]
pub(super) struct Branch {
    source: Source,
    pub(super) open: bool,
    pub(super) objects: Option<Vec<Object>>,
    /// The source has more tables than are listed.
    pub(super) cut: bool,
    /// The tables whose columns are shown.
    pub(super) opened: BTreeSet<TableName>,
    /// The tables whose columns are needed, though they may not be shown.
    wanted: BTreeSet<TableName>,
    pub(super) fields: BTreeMap<TableName, Vec<Field>>,
    pub(super) error: Option<String>,
    worker: Option<Worker>,
    reading: Option<(u64, Fetch)>,
    /// What is shown may be old. It stays until the new list is there.
    stale: bool,
}

impl Branch {
    fn new(source: &Source) -> Self {
        Self {
            source: source.clone(),
            ..Self::default()
        }
    }

    /// Reads everything again.
    pub(super) fn refresh(&mut self) {
        self.stale = true;
        self.error = None;
    }

    /// Shows or hides the columns of a table.
    pub(super) fn toggle(&mut self, table: &TableName) {
        if !self.opened.remove(table) {
            self.opened.insert(table.clone());
            self.error = None;
        }
    }

    pub(super) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    fn next(&self) -> Option<Fetch> {
        if self.reading.is_some() || self.error.is_some() {
            return None;
        }
        if self.open && (self.objects.is_none() || self.stale) {
            return Some(Fetch::Objects);
        }
        let shown = self.opened.iter().filter(|_| self.open);
        let missing = shown
            .chain(&self.wanted)
            .find(|table| !self.fields.contains_key(table));
        missing.map(|table| Fetch::Fields(table.clone()))
    }

    fn receive(&mut self, event: Event) {
        let result = match event {
            Event::Page { rows, last, .. } => Ok((rows, last)),
            Event::Failed { error, .. } => Err(error),
            Event::Connected { .. } | Event::Exported { .. } => return,
        };
        let Some((_, fetch)) = self.reading.take() else {
            return;
        };
        let (rows, last) = match result {
            Ok(page) => page,
            Err(error) => {
                if let Fetch::Fields(table) = fetch {
                    self.opened.remove(&table);
                    self.wanted.remove(&table);
                } else {
                    self.stale = true;
                }
                self.error = Some(error);
                return;
            }
        };
        if !last && let Some(worker) = &self.worker {
            let _ = worker.commands.send(Command::Stop);
        }
        match fetch {
            Fetch::Objects => {
                let objects: Vec<Object> = rows.into_iter().filter_map(object).collect();
                self.cut = !last;
                self.fields.clear();
                let there = |table: &TableName| objects.iter().any(|object| object.name == *table);
                self.opened.retain(there);
                self.wanted.retain(there);
                self.objects = Some(objects);
            }
            Fetch::Fields(table) => {
                let fields = rows.into_iter().filter_map(field).collect();
                self.fields.insert(table, fields);
            }
        }
    }
}

fn object(row: super::Row) -> Option<Object> {
    let mut values = row.into_iter();
    let schema = values.next()?;
    let name = values.next()??;
    let view = values.next()?.as_deref() == Some("view");
    let rows = values.next().flatten();
    Some(Object {
        name: TableName { schema, name },
        view,
        rows: rows.and_then(|rows| rows.parse().ok()),
    })
}

fn field(row: super::Row) -> Option<Field> {
    let mut values = row.into_iter();
    Some(Field {
        name: values.next()??,
        kind: values.next()?.unwrap_or_default(),
        key: values.next()?.is_some(),
    })
}

fn in_memory(source: &Source) -> bool {
    source.kind == Kind::Sqlite && source.path.trim() == ":memory:"
}

impl Panel {
    pub(super) fn branch(&mut self, key: &str, source: &Source) -> &mut Branch {
        let branch = self
            .tree
            .entry(key.to_owned())
            .or_insert_with(|| Branch::new(source));
        if branch.source != *source {
            *branch = Branch {
                open: branch.open,
                ..Branch::new(source)
            };
        }
        branch
    }

    /// The columns of a table, when they are known. They are read if not.
    pub(super) fn table_fields(&mut self, key: &str, table: &TableName) -> Option<&[Field]> {
        let branch = self.tree.get_mut(key)?;
        if !branch.wanted.contains(table) {
            branch.wanted.insert(table.clone());
        }
        branch.fields.get(table).map(Vec::as_slice)
    }

    /// Starts over what the tree knows about the sources that `which` picks.
    pub(super) fn forget_branches(&mut self, which: impl Fn(&str, &Source) -> bool) {
        for (key, branch) in &mut self.tree {
            if which(key, &branch.source) {
                *branch = Branch {
                    open: branch.open,
                    ..Branch::new(&branch.source)
                };
            }
        }
    }

    /// The source of the read of the tree that this event answers.
    pub(super) fn answers_tree(&self, key: &str, event: &Event) -> bool {
        let (Event::Page { id, .. } | Event::Failed { id, .. }) = event else {
            return false;
        };
        self.tree
            .get(key)
            .and_then(|branch| branch.reading.as_ref())
            .is_some_and(|(reading, _)| reading == id)
    }

    pub(super) fn receive_tree(&mut self, key: &str, event: Event) {
        if let Some(branch) = self.tree.get_mut(key) {
            branch.receive(event);
        }
    }

    /// Takes what the connections of the tree read.
    pub(super) fn poll_tree(&mut self) {
        for branch in self.tree.values_mut() {
            while let Some(worker) = &branch.worker {
                match worker.events.try_recv() {
                    Ok(Event::Connected { version, .. }) => {
                        if let Some(version) = version {
                            self.versions.insert(branch.source.name.clone(), version);
                        }
                    }
                    Ok(event) => branch.receive(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        branch.worker = None;
                        if branch.reading.take().is_some() {
                            branch.error = Some(t!("database.error.no_result").into_owned());
                        }
                    }
                }
            }
        }
    }

    /// Starts the next read of the source with this key, when something is missing.
    pub(super) fn read_tree(
        &mut self,
        key: &str,
        (root, environment): (&Path, &str),
        ctx: &Context,
    ) {
        let Some((fetch, source)) = self
            .tree
            .get(key)
            .and_then(|branch| Some((branch.next()?, branch.source.clone())))
        else {
            return;
        };
        if !self.engine_enabled(source.kind) {
            return;
        }
        self.next_id += 1;
        let id = self.next_id;
        let command = Command::Query {
            id,
            sql: fetch.sql(&source),
            want: LISTED,
        };
        let sent = if in_memory(&source) {
            // Only its one connection can see it, and a read would end what that has open.
            let busy = self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.key == key)
                || matches!(&self.result, Some(Ok(output)) if output.key == key && output.rest == Rest::Open);
            if busy {
                return;
            }
            let link = self.link(key, &source, root, environment, ctx);
            link.worker.commands.send(command).is_ok()
        } else {
            if let Err(error) = exists(&source, root) {
                self.branch(key, &source).error = Some(error);
                return;
            }
            let client = self.engines.host(source.kind).client();
            let branch = self.branch(key, &source);
            let worker = branch.worker.get_or_insert_with(|| {
                let secret = super::stored_password(root, environment, &source.name);
                let connect = catalog_connection(client, root, &source, secret);
                let ctx = ctx.clone();
                worker::spawn(connect, move || ctx.request_repaint())
            });
            worker.commands.send(command).is_ok()
        };
        let branch = self.branch(key, &source);
        if sent {
            if fetch == Fetch::Objects {
                // A change from now on needs another read.
                branch.stale = false;
            }
            branch.reading = Some((id, fetch));
        } else {
            branch.worker = None;
            branch.error = Some(t!("database.error.worker_start").into_owned());
        }
    }
}

/// Looking at a `SQLite` file must not make an empty one.
pub(super) fn exists(source: &Source, root: &Path) -> Result<(), String> {
    let path = source.path.trim();
    if source.kind != Kind::Sqlite || path == ":memory:" {
        return Ok(());
    }
    if path.is_empty() {
        return Err(t!("database.error.sqlite_path_missing").into_owned());
    }
    if root.join(path).is_file() {
        return Ok(());
    }
    Err(t!("database.error.no_file", path = path).into_owned())
}

impl Fetch {
    fn sql(&self, source: &Source) -> String {
        match self {
            Self::Objects => objects(source),
            Self::Fields(table) => fields(source.kind, table),
        }
    }
}

/// The schema, the name, `view` or `table`, and about how many rows there are.
fn objects(source: &Source) -> String {
    match source.kind {
        // The same tables as in `information_schema`, which does not count rows.
        Kind::Postgres => "SELECT n.nspname, c.relname, \
             CASE WHEN c.relkind IN ('v', 'm') THEN 'view' ELSE 'table' END, \
             CASE WHEN c.reltuples > 0 THEN c.reltuples::bigint END \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') \
             AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' \
             AND (pg_catalog.pg_has_role(c.relowner, 'USAGE') \
             OR pg_catalog.has_table_privilege(c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER') \
             OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT, INSERT, UPDATE, REFERENCES')) \
             ORDER BY 1, 2"
            .into(),
        Kind::Mysql => "SELECT NULL, TABLE_NAME, \
             CASE WHEN TABLE_TYPE LIKE '%VIEW' THEN 'view' ELSE 'table' END, TABLE_ROWS \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() ORDER BY 2"
            .into(),
        Kind::Sqlite => {
            let from = |table: &str| {
                format!(
                    "SELECT NULL, name, type, NULL FROM {table} \
                     WHERE type IN ('table', 'view') AND name NOT GLOB 'sqlite_*'"
                )
            };
            let mut sql = from("sqlite_master");
            if in_memory(source) {
                sql = format!("{sql} UNION {}", from("sqlite_temp_master"));
            }
            format!("{sql} ORDER BY 2")
        }
    }
}

/// The name of each column, its type, and something when it is in the primary key.
fn fields(kind: Kind, table: &TableName) -> String {
    let name = hex(&table.name);
    match kind {
        Kind::Postgres => {
            let schema = hex(table.schema.as_deref().unwrap_or_default());
            format!(
                "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), \
                 CASE WHEN EXISTS (SELECT 1 FROM pg_catalog.pg_index i WHERE i.indrelid = c.oid \
                 AND i.indisprimary AND a.attnum = ANY (i.indkey)) THEN 'key' END \
                 FROM pg_catalog.pg_attribute a \
                 JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = convert_from(decode('{schema}', 'hex'), 'UTF8') \
                 AND c.relname = convert_from(decode('{name}', 'hex'), 'UTF8') \
                 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
            )
        }
        Kind::Mysql => format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, CASE WHEN COLUMN_KEY = 'PRI' THEN 'key' END \
             FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() \
             AND BINARY TABLE_NAME = X'{name}' ORDER BY ORDINAL_POSITION"
        ),
        Kind::Sqlite => {
            let name = table.name.replace('\'', "''");
            format!(
                "SELECT name, type, CASE WHEN pk > 0 THEN 'key' END \
                 FROM pragma_table_xinfo('{name}') WHERE hidden != 1 ORDER BY cid"
            )
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::App;
    use std::time::{Duration, Instant};

    fn source(path: &str) -> Source {
        Source {
            name: "shop".into(),
            kind: Kind::Sqlite,
            path: path.into(),
            ..Source::default()
        }
    }

    /// Reads until nothing is missing.
    fn settle(app: &mut App, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            app.poll_database();
            let root = app.workspace.as_ref().map(|w| w.root().to_path_buf());
            let root = root.unwrap_or_default();
            app.db.read_tree("Local/shop", (&root, "Local"), ctx);
            let branch = &app.db.tree["Local/shop"];
            if branch.reading.is_none() && branch.next().is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "the tree is not read");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn app(root: &Path, ctx: &Context) -> App {
        let mut app = App::new(ctx, None);
        app.recent_path = None;
        app.open_project(root, ctx);
        app
    }

    #[test]
    fn tables_views_and_columns_are_read() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        rusqlite::Connection::open(temp.path().join("shop.db"))?.execute_batch(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, total NUMERIC);
             CREATE VIEW sales AS SELECT total FROM orders;",
        )?;
        let ctx = Context::default();
        let mut app = app(temp.path(), &ctx);
        app.db.branch("Local/shop", &source("shop.db")).open = true;
        settle(&mut app, &ctx);
        let branch = &app.db.tree["Local/shop"];
        let objects = branch.objects.as_deref().unwrap_or_default();
        let seen: Vec<_> = objects
            .iter()
            .map(|object| (object.name.name.as_str(), object.view))
            .collect();
        assert_eq!(seen, [("orders", false), ("sales", true)]);
        let orders = objects[0].name.clone();
        app.db
            .branch("Local/shop", &source("shop.db"))
            .toggle(&orders);
        settle(&mut app, &ctx);
        let fields = &app.db.tree["Local/shop"].fields[&orders];
        let seen: Vec<_> = fields
            .iter()
            .map(|field| (field.name.as_str(), field.kind.as_str(), field.key))
            .collect();
        assert_eq!(seen, [("id", "INTEGER", true), ("total", "NUMERIC", false)]);
        Ok(())
    }

    #[test]
    fn looking_at_a_missing_file_does_not_make_it() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = app(temp.path(), &ctx);
        app.db.branch("Local/shop", &source("new.db")).open = true;
        settle(&mut app, &ctx);
        let error = app.db.tree["Local/shop"].error.clone();
        assert!(error.is_some_and(|error| error.contains("new.db")));
        assert!(!temp.path().join("new.db").exists());
        Ok(())
    }

    #[test]
    fn a_refresh_keeps_the_open_tables_that_are_still_there() {
        let table = |name: &str| TableName {
            schema: None,
            name: name.into(),
        };
        let mut branch = Branch {
            open: true,
            opened: BTreeSet::from([table("orders"), table("gone")]),
            reading: Some((1, Fetch::Objects)),
            ..Branch::default()
        };
        let row = |name: &str| vec![None, Some(name.into()), Some("table".into()), None];
        branch.receive(Event::Page {
            id: 1,
            columns: Vec::new(),
            rows: vec![row("orders")],
            last: true,
        });
        assert_eq!(branch.opened, BTreeSet::from([table("orders")]));
        assert_eq!(branch.next(), Some(Fetch::Fields(table("orders"))));
        // A change while the tables are read is not lost.
        branch.reading = Some((2, Fetch::Objects));
        branch.refresh();
        branch.receive(Event::Page {
            id: 2,
            columns: Vec::new(),
            rows: vec![row("orders")],
            last: true,
        });
        assert_eq!(branch.next(), Some(Fetch::Objects));
    }
}
