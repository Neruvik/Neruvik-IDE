//! What the page of a table reads, each time on a connection of its own: what the table is made
//! of, and one page of its rows.

use super::super::catalog::{Secret, catalog_connection, hex};
use super::super::{Kind, Source, Table, TableName, plugin, quote_identifier, tree};
use super::{Filter, PAGE};
use crate::table::Order;
use neruvik_database::driver::{Next, Page, Pager, Row};
use neruvik_database::protocol::{self, MysqlOperation, MysqlReply, MysqlResult, MysqlWorkspace};
use neruvik_plugin_host::{Client, Effect, RequestOptions};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The most rows read about the structure, such as its columns.
const MOST: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Column {
    pub(super) name: String,
    pub(super) kind: String,
    /// In the primary key.
    pub(super) key: bool,
    pub(super) nullable: bool,
    pub(super) default: Option<String>,
    pub(super) extra: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Index {
    pub(super) name: String,
    pub(super) kind: IndexKind,
    /// Its columns or expressions, and whether they go down.
    pub(super) columns: Vec<(String, bool)>,
    pub(super) method: String,
    /// It has nothing that the dialog does not know, so it can be made again there.
    pub(super) simple: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum IndexKind {
    #[default]
    Plain,
    Unique,
    Primary,
}

/// A foreign key.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Relation {
    pub(super) name: String,
    /// The columns of the table of the page.
    pub(super) columns: Vec<String>,
    /// The table at the other end, and its columns.
    pub(super) table: TableName,
    pub(super) others: Vec<String>,
    /// What happens when the row at the other end changes or goes.
    pub(super) rules: String,
    /// The other table refers to this one.
    pub(super) incoming: bool,
}

/// What a table is made of.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Structure {
    /// The schema that the server knows the table by, where the tree leaves it out.
    pub(super) schema: Option<String>,
    pub(super) engine: Option<String>,
    /// About how many rows it has, when the server keeps count.
    pub(super) about: Option<u64>,
    pub(super) columns: Vec<Column>,
    pub(super) indexes: Vec<Index>,
    pub(super) relations: Vec<Relation>,
    /// The name and the condition. `None` when the engine does not list them.
    pub(super) checks: Option<Vec<(String, String)>>,
    pub(super) ddl: String,
}

impl Structure {
    pub(super) fn keys(&self) -> Vec<&str> {
        let keys = self.columns.iter().filter(|column| column.key);
        keys.map(|column| column.name.as_str()).collect()
    }

    pub(super) fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.name == name)
    }
}

/// One page of the rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Rows {
    pub(super) table: Table,
    /// There are more after them.
    pub(super) more: bool,
    /// The server sent less than a page, as it was too much at once.
    pub(super) cut: bool,
    pub(super) elapsed: Duration,
}

pub(super) struct Reply {
    /// Left out when it was known before.
    pub(super) structure: Option<Result<Structure, String>>,
    pub(super) rows: Result<Rows, String>,
}

/// Which rows are read.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Wanted {
    pub(super) page: usize,
    pub(super) order: Option<(String, Order)>,
    pub(super) filter: Option<Filter>,
}

/// Where to read from, for a thread of its own.
pub(super) struct Server {
    pub(super) client: Client,
    pub(super) root: PathBuf,
    pub(super) source: Source,
    pub(super) secret: Secret,
}

enum Session {
    Mysql {
        client: Client,
        source: Source,
        password: Option<String>,
    },
    Other(Box<dyn neruvik_database::driver::Connection>),
}

impl Server {
    /// Reads the structure, when it is not `known`, and the rows.
    pub(super) fn read(
        self,
        table: &TableName,
        known: Option<&Structure>,
        wanted: &Wanted,
    ) -> Reply {
        let kind = self.source.kind;
        let mut session = match self.connect() {
            Ok(session) => session,
            Err(error) => {
                return Reply {
                    structure: known.is_none().then(|| Err(error.clone())),
                    rows: Err(error),
                };
            }
        };
        let fresh = known.is_none().then(|| session.structure(kind, table));
        let keys = match (&fresh, known) {
            (Some(Ok(structure)), _) | (_, Some(structure)) => structure.keys(),
            _ => Vec::new(),
        };
        let started = Instant::now();
        let rows = session.read(vec![rows_sql(kind, table, wanted, &keys)], PAGE + 1);
        let elapsed = started.elapsed();
        let rows = rows.map(|tables| {
            let (mut table, cut) = tables.into_iter().next().unwrap_or_default();
            let more = table.rows.len() > PAGE || cut;
            table.rows.truncate(PAGE);
            Rows {
                table,
                more,
                cut,
                elapsed,
            }
        });
        Reply {
            structure: fresh,
            rows,
        }
    }

    /// Runs one query that only reads, and says whether some of its rows are missing.
    pub(super) fn query(self, sql: String) -> Result<(Table, bool), String> {
        let tables = self.connect()?.read(vec![sql], MOST)?;
        let first = tables.into_iter().next();
        first.ok_or_else(|| t!("database.error.no_result").into_owned())
    }

    fn connect(self) -> Result<Session, String> {
        let Self {
            client,
            root,
            source,
            secret,
        } = self;
        if source.kind == Kind::Mysql {
            return Ok(Session::Mysql {
                client,
                password: secret(),
                source,
            });
        }
        tree::exists(&source, &root)?;
        catalog_connection(client, &root, &source, secret)().map(Session::Other)
    }

    /// Changes cells or an index, which only `MySQL` can.
    pub(super) fn change(self, operation: MysqlOperation) -> Result<MysqlReply, String> {
        let password = (self.secret)();
        invoke(&self.client, self.source, password, operation)
    }
}

impl Session {
    /// Runs each query, and gives its rows and whether some of them are missing.
    fn read(&mut self, queries: Vec<String>, most: usize) -> Result<Vec<(Table, bool)>, String> {
        match self {
            Self::Mysql {
                client,
                source,
                password,
            } => {
                let operation = MysqlOperation::Read(queries);
                match invoke(client, source.clone(), password.clone(), operation)? {
                    MysqlReply::Results(results) => Ok(results.into_iter().map(known).collect()),
                    MysqlReply::Conflict { .. } | MysqlReply::MissingRow => {
                        Err(t!("database.error.no_result").into_owned())
                    }
                }
            }
            Self::Other(connection) => queries
                .iter()
                .map(|sql| {
                    let mut table = Table::default();
                    let mut cut = false;
                    let mut take = |page: Page<'_>| {
                        table.columns = page.columns.to_vec();
                        table.rows.extend(page.rows);
                        cut = !page.last;
                        Next::Stop
                    };
                    connection.begin();
                    connection.stream(sql, &mut Pager::new(most, &mut take))?;
                    Ok((table, cut))
                })
                .collect(),
        }
    }

    fn structure(&mut self, kind: Kind, table: &TableName) -> Result<Structure, String> {
        let mut queries = structure_sql(kind, table);
        let checks = checks_sql(kind, table);
        let whole = checks.map(|checks| {
            let mut queries = queries.clone();
            queries.push(checks);
            self.read(queries, MOST)
        });
        // An older server does not list the checks.
        let tables = match whole {
            Some(Ok(tables)) => tables,
            _ => self.read(std::mem::take(&mut queries), MOST)?,
        };
        Ok(structure(kind, table, tables))
    }
}

fn known(result: MysqlResult) -> (Table, bool) {
    let table = Table {
        columns: result.columns,
        rows: result.rows,
    };
    (table, result.truncated)
}

fn invoke(
    client: &Client,
    source: Source,
    password: Option<String>,
    operation: MysqlOperation,
) -> Result<MysqlReply, String> {
    let effect = if matches!(operation, MysqlOperation::Read(_)) {
        Effect::ReadOnly
    } else {
        Effect::MayWrite
    };
    let request = MysqlWorkspace {
        source,
        password,
        operation,
    };
    let options = RequestOptions {
        locale: &rust_i18n::locale(),
        effect,
        timeout: Duration::from_secs(60),
    };
    client
        .invoke(protocol::MYSQL_WORKSPACE, &request, options)
        .map_err(|error| match error {
            neruvik_plugin_host::Error::Backend(message)
                if message == "Unknown database method" =>
            {
                t!("database.table.old_engine").into_owned()
            }
            error => plugin::plugin_error(error),
        })
}

/// A text in a query, whatever characters it has.
fn literal(kind: Kind, value: &str) -> String {
    match kind {
        Kind::Mysql => format!("CONVERT(X'{}' USING utf8mb4)", hex(value)),
        Kind::Postgres => format!("convert_from(decode('{}', 'hex'), 'UTF8')", hex(value)),
        Kind::Sqlite => format!("'{}'", value.replace('\'', "''")),
    }
}

/// One row more than a page says whether there is another page.
pub(super) fn rows_sql(kind: Kind, table: &TableName, wanted: &Wanted, keys: &[&str]) -> String {
    let mut sql = format!("SELECT * FROM {}", table.quoted(kind));
    if let Some(Filter { column, value }) = &wanted.filter {
        let column = quote_identifier(column, kind);
        let value = literal(kind, value);
        // The other engines do not compare a number with a text.
        let _ = match kind {
            Kind::Mysql => write!(sql, " WHERE {column} = {value}"),
            Kind::Postgres | Kind::Sqlite => {
                write!(sql, " WHERE CAST({column} AS TEXT) = {value}")
            }
        };
    }
    let mut order = Vec::new();
    if let Some((column, direction)) = &wanted.order {
        let direction = match direction {
            Order::Up => "ASC",
            Order::Down => "DESC",
        };
        order.push(format!("{} {direction}", quote_identifier(column, kind)));
    }
    // Without an order of its own a row could be on two pages.
    let chosen = wanted.order.as_ref().map(|(column, _)| column.as_str());
    let keys = keys.iter().filter(|key| Some(**key) != chosen);
    order.extend(keys.map(|key| quote_identifier(key, kind)));
    if !order.is_empty() {
        let _ = write!(sql, " ORDER BY {}", order.join(", "));
    }
    let _ = write!(
        sql,
        " LIMIT {} OFFSET {}",
        PAGE + 1,
        wanted.page.saturating_mul(PAGE)
    );
    sql
}

/// What the table is, its columns, indexes, relations and the statement that makes it. The
/// columns of each answer are the ones that [`structure`] takes.
fn structure_sql(kind: Kind, table: &TableName) -> Vec<String> {
    match kind {
        Kind::Mysql => mysql_sql(table),
        Kind::Postgres => postgres_sql(table),
        Kind::Sqlite => sqlite_sql(table),
    }
}

fn mysql_sql(table: &TableName) -> Vec<String> {
    let schema = table.schema.as_deref().map_or_else(
        || "DATABASE()".to_owned(),
        |name| literal(Kind::Mysql, name),
    );
    let name = literal(Kind::Mysql, &table.name);
    let qualified = table.quoted(Kind::Mysql);
    let relation = "FROM information_schema.KEY_COLUMN_USAGE k \
        JOIN information_schema.REFERENTIAL_CONSTRAINTS r ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA \
        AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME";
    vec![
        format!(
            "SELECT TABLE_SCHEMA, ENGINE, TABLE_ROWS FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {name}"
        ),
        format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, CASE WHEN COLUMN_KEY = 'PRI' THEN 'key' END, IS_NULLABLE, \
             COLUMN_DEFAULT, EXTRA FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {name} ORDER BY ORDINAL_POSITION"
        ),
        format!("SHOW INDEX FROM {qualified}"),
        format!(
            "SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, NULLIF(k.REFERENCED_TABLE_SCHEMA, DATABASE()), \
             k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, \
             CONCAT(r.UPDATE_RULE, ' \u{b7} ', r.DELETE_RULE), NULL, k.ORDINAL_POSITION {relation} \
             WHERE k.TABLE_SCHEMA = {schema} AND k.TABLE_NAME = {name} AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             UNION ALL SELECT k.CONSTRAINT_NAME, k.REFERENCED_COLUMN_NAME, NULLIF(k.TABLE_SCHEMA, DATABASE()), \
             k.TABLE_NAME, k.COLUMN_NAME, CONCAT(r.UPDATE_RULE, ' \u{b7} ', r.DELETE_RULE), 'in', \
             k.ORDINAL_POSITION {relation} \
             WHERE k.REFERENCED_TABLE_SCHEMA = {schema} AND k.REFERENCED_TABLE_NAME = {name} \
             ORDER BY 7, 4, 1, 8"
        ),
        format!("SHOW CREATE TABLE {qualified}"),
    ]
}

fn postgres_sql(table: &TableName) -> Vec<String> {
    let oid = postgres_table(table);
    let rule = |column: &str| {
        format!(
            "CASE {column} WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' \
             WHEN 'n' THEN 'SET NULL' ELSE 'SET DEFAULT' END"
        )
    };
    let rules = format!(
        "{} || ' \u{b7} ' || {}",
        rule("r.confupdtype"),
        rule("r.confdeltype")
    );
    let relation = |own: &str, other: &str, table: &str, way: &str| {
        format!(
            "SELECT r.conname, a.attname, n.nspname, c.relname, b.attname, {rules}, {way}, k.at \
             FROM pg_catalog.pg_constraint r \
             CROSS JOIN LATERAL unnest(r.conkey, r.confkey) WITH ORDINALITY AS k(con, conf, at) \
             JOIN pg_catalog.pg_class c ON c.oid = r.{table} \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = {oid} AND a.attnum = k.{own} \
             JOIN pg_catalog.pg_attribute b ON b.attrelid = r.{table} AND b.attnum = k.{other} \
             WHERE r.contype = 'f' AND r.{} = {oid}",
            if table == "confrelid" {
                "conrelid"
            } else {
                "confrelid"
            }
        )
    };
    let key = "EXISTS (SELECT 1 FROM pg_catalog.pg_index i WHERE i.indrelid = a.attrelid \
               AND i.indisprimary AND a.attnum = ANY (i.indkey))";
    vec![
        format!(
            "SELECT NULL, NULL, CASE WHEN c.reltuples > 0 THEN c.reltuples::bigint END \
             FROM pg_catalog.pg_class c WHERE c.oid = {oid}"
        ),
        // Older servers do not have all of the columns that are read from the JSON.
        format!(
            "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), \
             CASE WHEN {key} THEN 'key' END, CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END, \
             pg_catalog.pg_get_expr(d.adbin, d.adrelid), \
             CASE WHEN coalesce(to_jsonb(a)->>'attidentity', '') <> '' THEN 'identity' \
             WHEN coalesce(to_jsonb(a)->>'attgenerated', '') <> '' THEN 'generated' END \
             FROM pg_catalog.pg_attribute a \
             LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = {oid} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
        ),
        format!(
            "SELECT i.relname, CASE WHEN x.indisunique THEN 'YES' ELSE 'NO' END, \
             pg_catalog.pg_get_indexdef(x.indexrelid, k.at, true), \
             CASE WHEN k.at <= array_length(x.indoption::int[], 1) + 1 \
             AND (x.indoption[k.at - 1] & 1) = 1 THEN 'D' END, upper(m.amname), \
             CASE WHEN x.indisprimary THEN 'key' END \
             FROM pg_catalog.pg_index x JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid \
             JOIN pg_catalog.pg_am m ON m.oid = i.relam \
             CROSS JOIN LATERAL generate_series(1, x.indnatts::int) AS k(at) \
             WHERE x.indrelid = {oid} ORDER BY NOT x.indisprimary, i.relname, k.at"
        ),
        format!(
            "{} UNION ALL {} ORDER BY 7 NULLS FIRST, 3, 4, 1, 8",
            relation("con", "conf", "confrelid", "NULL"),
            relation("conf", "con", "conrelid", "'in'")
        ),
        postgres_ddl(&oid),
    ]
}

fn postgres_table(table: &TableName) -> String {
    let name = literal(Kind::Postgres, &table.name);
    let schema = literal(Kind::Postgres, table.schema.as_deref().unwrap_or("public"));
    format!(
        "(SELECT t.oid FROM pg_catalog.pg_class t \
         JOIN pg_catalog.pg_namespace s ON s.oid = t.relnamespace \
         WHERE t.relname = {name} AND s.nspname = {schema})"
    )
}

/// The server has no statement that gives this, so it is put together from its parts.
fn postgres_ddl(oid: &str) -> String {
    format!(
        "SELECT NULL, CASE \
         WHEN c.relkind = 'v' THEN 'CREATE VIEW ' || c.oid::regclass || E' AS\\n' || pg_catalog.pg_get_viewdef(c.oid, true) \
         WHEN c.relkind = 'm' THEN 'CREATE MATERIALIZED VIEW ' || c.oid::regclass || E' AS\\n' || pg_catalog.pg_get_viewdef(c.oid, true) \
         ELSE 'CREATE TABLE ' || c.oid::regclass || E' (\\n' || (SELECT string_agg(l.line, E',\\n' ORDER BY l.part, l.at) FROM ( \
         SELECT 1 AS part, a.attnum::int AS at, '    ' || quote_ident(a.attname) || ' ' \
         || pg_catalog.format_type(a.atttypid, a.atttypmod) \
         || CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END \
         || CASE WHEN coalesce(to_jsonb(a)->>'attidentity', '') = 'a' THEN ' GENERATED ALWAYS AS IDENTITY' \
         WHEN coalesce(to_jsonb(a)->>'attidentity', '') = 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY' \
         WHEN coalesce(to_jsonb(a)->>'attgenerated', '') = 's' \
         THEN ' GENERATED ALWAYS AS (' || pg_catalog.pg_get_expr(d.adbin, d.adrelid) || ') STORED' \
         WHEN d.adbin IS NOT NULL THEN ' DEFAULT ' || pg_catalog.pg_get_expr(d.adbin, d.adrelid) ELSE '' END AS line \
         FROM pg_catalog.pg_attribute a \
         LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         UNION ALL SELECT 2, row_number() OVER (ORDER BY r.contype <> 'p', r.conname)::int, \
         '    CONSTRAINT ' || quote_ident(r.conname) || ' ' || pg_catalog.pg_get_constraintdef(r.oid) \
         FROM pg_catalog.pg_constraint r WHERE r.conrelid = c.oid AND r.contype IN ('p', 'u', 'f', 'c', 'x')) l) \
         || E'\\n);' END \
         || coalesce((SELECT string_agg(E'\\n\\n' || pg_catalog.pg_get_indexdef(i.indexrelid) || ';', '' ORDER BY i.indexrelid) \
         FROM pg_catalog.pg_index i WHERE i.indrelid = c.oid \
         AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint r WHERE r.conindid = i.indexrelid AND r.conrelid = c.oid)), '') \
         FROM pg_catalog.pg_class c WHERE c.oid = {oid}"
    )
}

fn sqlite_sql(table: &TableName) -> Vec<String> {
    let name = literal(Kind::Sqlite, &table.name);
    vec![
        "SELECT NULL, NULL, NULL".to_owned(),
        format!(
            "SELECT name, type, CASE WHEN pk > 0 THEN 'key' END, \
             CASE WHEN \"notnull\" THEN 'NO' ELSE 'YES' END, dflt_value, \
             CASE WHEN hidden IN (2, 3) THEN 'generated' END \
             FROM pragma_table_xinfo({name}) WHERE hidden != 1 ORDER BY cid"
        ),
        format!(
            "SELECT l.name, CASE WHEN l.\"unique\" THEN 'YES' ELSE 'NO' END, coalesce(c.name, '(\u{2026})'), \
             CASE WHEN c.\"desc\" THEN 'D' END, 'BTREE', CASE WHEN l.origin = 'pk' THEN 'key' END \
             FROM pragma_index_list({name}) l JOIN pragma_index_xinfo(l.name) c \
             WHERE c.key ORDER BY l.origin != 'pk', l.name, c.seqno"
        ),
        format!(
            "SELECT 'fk_' || f.id, f.\"from\", NULL, f.\"table\", f.\"to\", \
             f.on_update || ' \u{b7} ' || f.on_delete, NULL, f.seq \
             FROM pragma_foreign_key_list({name}) f \
             UNION ALL SELECT 'fk_' || f.id, f.\"to\", NULL, m.name, f.\"from\", \
             f.on_update || ' \u{b7} ' || f.on_delete, 'in', f.seq \
             FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f \
             WHERE m.type = 'table' AND f.\"table\" = {name} COLLATE NOCASE ORDER BY 7, 4, 1, 8"
        ),
        format!(
            "SELECT NULL, group_concat(sql || ';', char(10) || char(10)) FROM \
             (SELECT sql FROM sqlite_master WHERE tbl_name = {name} COLLATE NOCASE AND sql IS NOT NULL \
             ORDER BY type NOT IN ('table', 'view'), type, name)"
        ),
    ]
}

/// `None` for an engine that only has them in the text of the table.
fn checks_sql(kind: Kind, table: &TableName) -> Option<String> {
    match kind {
        Kind::Mysql => {
            let schema = table
                .schema
                .as_deref()
                .map_or_else(|| "DATABASE()".to_owned(), |name| literal(kind, name));
            let name = literal(kind, &table.name);
            Some(format!(
                "SELECT CONSTRAINT_NAME, CHECK_CLAUSE FROM information_schema.CHECK_CONSTRAINTS \
                 JOIN information_schema.TABLE_CONSTRAINTS tc USING (CONSTRAINT_SCHEMA, CONSTRAINT_NAME) \
                 WHERE tc.TABLE_SCHEMA = {schema} AND tc.TABLE_NAME = {name} AND tc.CONSTRAINT_TYPE = 'CHECK'"
            ))
        }
        Kind::Postgres => Some(format!(
            "SELECT conname, pg_catalog.pg_get_expr(conbin, conrelid) FROM pg_catalog.pg_constraint \
             WHERE contype = 'c' AND conrelid = {} ORDER BY 1",
            postgres_table(table)
        )),
        Kind::Sqlite => None,
    }
}

fn field(row: &[Option<String>], at: usize) -> Option<&str> {
    row.get(at)?.as_deref()
}

/// Takes the answers of [`structure_sql`] and [`checks_sql`].
fn structure(kind: Kind, table: &TableName, tables: Vec<(Table, bool)>) -> Structure {
    let mut tables = tables.into_iter().map(|(table, _)| table);
    let mut next = || tables.next().unwrap_or_default();
    let facts = next();
    let facts = facts.rows.first();
    let fact = |at| facts.and_then(|row| field(row, at));
    let columns = next().rows;
    let columns = columns.iter().filter_map(|row| {
        Some(Column {
            name: field(row, 0)?.to_owned(),
            kind: field(row, 1).unwrap_or_default().to_owned(),
            key: field(row, 2).is_some(),
            nullable: field(row, 3) != Some("NO"),
            default: field(row, 4).map(str::to_owned),
            extra: field(row, 5).unwrap_or_default().to_owned(),
        })
    });
    let columns = columns.collect();
    let indexes = next();
    let indexes = if kind == Kind::Mysql {
        mysql_indexes(&indexes)
    } else {
        indexes_of(&indexes.rows)
    };
    let relations = relations(&next().rows);
    let ddl = next();
    let ddl = ddl.rows.first().and_then(|row| field(row, 1));
    let checks = tables.next().map(|checks| {
        let rows = checks.rows.iter();
        rows.filter_map(|row| Some((field(row, 0)?.to_owned(), field(row, 1)?.to_owned())))
            .collect()
    });
    Structure {
        schema: fact(0).map(str::to_owned).or_else(|| table.schema.clone()),
        engine: fact(1).map(str::to_owned),
        about: fact(2).and_then(|rows| rows.parse().ok()),
        columns,
        indexes,
        relations,
        checks,
        ddl: ddl.unwrap_or_default().to_owned(),
    }
}

/// One row for each column: the name, unique, the column, down, the method and the primary key.
fn indexes_of(rows: &[Row]) -> Vec<Index> {
    let mut indexes: Vec<Index> = Vec::new();
    for row in rows {
        let Some(name) = field(row, 0) else {
            continue;
        };
        let column = field(row, 2).unwrap_or_default().to_owned();
        let column = (column, field(row, 3) == Some("D"));
        if let Some(index) = indexes.last_mut().filter(|index| index.name == name) {
            index.columns.push(column);
            continue;
        }
        indexes.push(Index {
            name: name.to_owned(),
            kind: match (field(row, 5), field(row, 1)) {
                (Some(_), _) => IndexKind::Primary,
                (None, Some("YES")) => IndexKind::Unique,
                (None, _) => IndexKind::Plain,
            },
            columns: vec![column],
            method: field(row, 4).unwrap_or_default().to_owned(),
            simple: false,
        });
    }
    indexes
}

/// The columns of `SHOW INDEX` are not the same on every server.
fn mysql_indexes(table: &Table) -> Vec<Index> {
    let get = |row: &Row, name: &str| {
        let mut columns = table.columns.iter();
        let at = columns.position(|column| column.eq_ignore_ascii_case(name))?;
        field(row, at).map(str::to_owned)
    };
    let mut rows: Vec<&Row> = table.rows.iter().collect();
    rows.sort_by_key(|row| {
        let name = get(row, "Key_name");
        let at = get(row, "Seq_in_index").and_then(|at| at.parse::<u32>().ok());
        (name.as_deref() != Some("PRIMARY"), name, at)
    });
    let mut indexes: Vec<Index> = Vec::new();
    for row in rows {
        let name = get(row, "Key_name").unwrap_or_default();
        let column = get(row, "Column_name");
        let method = get(row, "Index_type").unwrap_or_default();
        let hidden = get(row, "Visible").is_some_and(|visible| visible == "NO")
            || get(row, "Ignored").is_some_and(|ignored| ignored == "YES");
        let simple = column.is_some()
            && method == "BTREE"
            && get(row, "Sub_part").is_none()
            && get(row, "Index_comment").is_none_or(|comment| comment.is_empty())
            && !hidden;
        let named = column
            .or_else(|| get(row, "Expression"))
            .unwrap_or_default();
        let column = (named, get(row, "Collation").as_deref() == Some("D"));
        if let Some(index) = indexes.last_mut().filter(|index| index.name == name) {
            index.columns.push(column);
            index.simple &= simple;
            continue;
        }
        let kind = if name == "PRIMARY" {
            IndexKind::Primary
        } else if get(row, "Non_unique").as_deref() == Some("0") {
            IndexKind::Unique
        } else {
            IndexKind::Plain
        };
        indexes.push(Index {
            simple: simple && kind != IndexKind::Primary,
            name,
            kind,
            columns: vec![column],
            method,
        });
    }
    indexes
}

/// One row for each pair of columns: the name, the own column, the schema, the table and the
/// column at the other end, the rules, and whether the other table refers to this one.
fn relations(rows: &[Row]) -> Vec<Relation> {
    let mut relations: Vec<Relation> = Vec::new();
    for row in rows {
        let (Some(name), Some(other)) = (field(row, 0), field(row, 3)) else {
            continue;
        };
        let table = TableName {
            schema: field(row, 2).map(str::to_owned),
            name: other.to_owned(),
        };
        let incoming = field(row, 6).is_some();
        let own = field(row, 1).map(str::to_owned);
        let there = field(row, 4).map(str::to_owned);
        let last = relations.last_mut().filter(|relation| {
            relation.name == name && relation.table == table && relation.incoming == incoming
        });
        if let Some(relation) = last {
            relation.columns.extend(own);
            relation.others.extend(there);
            continue;
        }
        relations.push(Relation {
            name: name.to_owned(),
            columns: own.into_iter().collect(),
            table,
            others: there.into_iter().collect(),
            rules: field(row, 5).unwrap_or_default().to_owned(),
            incoming,
        });
    }
    relations
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str) -> TableName {
        TableName {
            schema: None,
            name: name.into(),
        }
    }

    fn texts(values: &[Option<&str>]) -> Row {
        values
            .iter()
            .map(|value| value.map(str::to_owned))
            .collect()
    }

    #[test]
    fn a_page_has_the_filter_the_order_and_the_key() {
        let wanted = Wanted {
            page: 2,
            order: Some(("total".into(), Order::Down)),
            filter: Some(Filter {
                column: "na\"me".into(),
                value: "O'Neil".into(),
            }),
        };
        assert_eq!(
            rows_sql(Kind::Sqlite, &table("orders"), &wanted, &["id", "total"]),
            "SELECT * FROM \"orders\" WHERE CAST(\"na\"\"me\" AS TEXT) = 'O''Neil' \
             ORDER BY \"total\" DESC, \"id\" LIMIT 101 OFFSET 200"
        );
        let sql = rows_sql(Kind::Mysql, &table("orders"), &Wanted::default(), &[]);
        assert_eq!(sql, "SELECT * FROM `orders` LIMIT 101 OFFSET 0");
        let sql = rows_sql(Kind::Mysql, &table("orders"), &wanted, &[]);
        assert!(
            sql.contains("= CONVERT(X'4f274e65696c' USING utf8mb4)"),
            "{sql}"
        );
    }

    #[test]
    fn the_indexes_of_mysql_are_put_together() {
        let columns = [
            "Non_unique",
            "Key_name",
            "Seq_in_index",
            "Column_name",
            "Collation",
            "Sub_part",
            "Index_type",
            "Index_comment",
        ];
        let row = |unique, name, at, column, way, part| {
            texts(&[
                Some(unique),
                Some(name),
                Some(at),
                Some(column),
                Some(way),
                part,
                Some("BTREE"),
                Some(""),
            ])
        };
        let raw = Table {
            columns: columns.map(str::to_owned).to_vec(),
            rows: vec![
                row("1", "by_name", "2", "id", "D", None),
                row("1", "by_name", "1", "name", "A", None),
                row("1", "begin", "1", "note", "A", Some("10")),
                row("0", "PRIMARY", "1", "id", "A", None),
            ],
        };
        let indexes = mysql_indexes(&raw);
        let names: Vec<_> = indexes.iter().map(|index| index.name.as_str()).collect();
        assert_eq!(names, ["PRIMARY", "begin", "by_name"]);
        assert_eq!(indexes[0].kind, IndexKind::Primary);
        assert!(
            !indexes[1].simple,
            "a part of a column is not in the dialog"
        );
        assert!(indexes[2].simple);
        let columns = [("name".to_owned(), false), ("id".to_owned(), true)];
        assert_eq!(indexes[2].columns, columns);
    }

    #[test]
    fn a_relation_with_two_columns_is_one() {
        let row = |own, there, way| {
            texts(&[
                Some("fk"),
                Some(own),
                None,
                Some("orders"),
                Some(there),
                Some("CASCADE"),
                way,
            ])
        };
        let found = relations(&[
            row("a", "b", None),
            row("c", "d", None),
            row("id", "parent", Some("in")),
        ]);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].columns.len(), found[0].others.len()), (2, 2));
        assert!(found[1].incoming && !found[0].incoming);
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn the_structure_and_rows_of_sqlite_are_read() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        rusqlite::Connection::open(temp.path().join("shop.db"))?.execute_batch(
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
             CREATE TABLE orders (id INTEGER PRIMARY KEY, customer INTEGER REFERENCES customers(id) ON DELETE CASCADE,
               total NUMERIC DEFAULT 0, twice AS (total * 2));
             CREATE INDEX by_total ON orders (total DESC, id);
             INSERT INTO orders (id, total) VALUES (1, 5), (2, 7);",
        )?;
        let open = neruvik_database::sqlite::Sqlite::open(temp.path(), "shop.db")?;
        let mut session = Session::Other(Box::new(open));
        let orders = session.structure(Kind::Sqlite, &table("orders"))?;
        assert_eq!(orders.keys(), ["id"]);
        let seen: Vec<_> = orders
            .columns
            .iter()
            .map(|column| {
                (
                    column.name.as_str(),
                    column.default.as_deref(),
                    column.extra.as_str(),
                )
            })
            .collect();
        let wanted = [
            ("id", None, ""),
            ("customer", None, ""),
            ("total", Some("0"), ""),
            ("twice", None, "generated"),
        ];
        assert_eq!(seen, wanted);
        let columns = [("total".to_owned(), true), ("id".to_owned(), false)];
        assert_eq!(orders.indexes[0].columns, columns);
        let relation = &orders.relations[0];
        assert_eq!(relation.table, table("customers"));
        assert_eq!(relation.rules, "NO ACTION \u{b7} CASCADE");
        assert!(orders.ddl.starts_with("CREATE TABLE orders"));
        assert!(orders.ddl.contains("CREATE INDEX by_total"));
        assert_eq!(orders.checks, None);
        let customers = session.structure(Kind::Sqlite, &table("customers"))?;
        assert!(customers.relations[0].incoming);
        assert_eq!(customers.relations[0].others, ["customer"]);
        assert_eq!(customers.indexes[0].kind, IndexKind::Unique);
        let wanted = Wanted {
            order: Some(("total".into(), Order::Down)),
            filter: Some(Filter {
                column: "id".into(),
                value: "2".into(),
            }),
            page: 0,
        };
        let sql = rows_sql(Kind::Sqlite, &table("orders"), &wanted, &["id"]);
        let rows = session.read(vec![sql], PAGE + 1)?;
        assert_eq!(
            rows[0].0.rows,
            [texts(&[Some("2"), None, Some("7"), Some("14")])]
        );
        Ok(())
    }
}
