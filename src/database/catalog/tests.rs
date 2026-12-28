use super::{
    Catalog, Event, Fetch, Kind, Read, Scope, Source, TableName, catalog_connection, plugin,
};
use crate::database::{driver, quote_identifier};
use std::path::Path;

#[test]
fn a_late_memory_page_cannot_fill_the_catalog_of_another_source() {
    let event = Event::Page {
        id: 1,
        columns: vec!["name".into()],
        rows: vec![vec![Some("private_table".into())]],
        last: true,
    };
    let scope = Scope::new(
        "Stage",
        Source {
            name: "SQLite".into(),
            kind: Kind::Sqlite,
            ..Source::default()
        },
    );
    let mut catalog = Catalog {
        scope: Some(scope),
        pending: Some(Read {
            id: 2,
            fetch: Fetch::Tables,
        }),
        ..Catalog::default()
    };
    assert!(!catalog.accepts_memory("Local/SQLite", &event));
    assert!(!catalog.accepts_memory("Stage/SQLite", &event));
    catalog.invalidate("Stage/SQLite");
    assert!(catalog.schema.tables.is_none());
    assert!(catalog.pending.is_none());
}

#[test]
fn completion_does_not_create_a_sqlite_file() -> std::io::Result<()> {
    if std::env::var_os("NERUVIK_QA_DATABASE_PLUGIN_DIR").is_none() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let path = "missing#db.sqlite";
    let source = Source {
        name: "SQLite".into(),
        path: path.into(),
        kind: Kind::Sqlite,
        ..Source::default()
    };
    let host = plugin::bundled(Kind::Sqlite);
    let connect = catalog_connection(host.client(), temp.path(), &Scope::new("Local", source));
    let result = connect();
    assert!(result.is_err());
    assert!(temp.path().read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn postgres_lists_a_quoted_table_and_its_columns() {
    server_catalog(Kind::Postgres, "NERUVIK_TEST_POSTGRES");
}

#[test]
fn mysql_lists_a_quoted_table_and_its_columns() {
    server_catalog(Kind::Mysql, "NERUVIK_TEST_MYSQL");
}

fn server_catalog(kind: Kind, variable: &str) {
    let Ok(spec) = std::env::var(variable) else {
        return;
    };
    let [host, port, user, password, database]: [&str; 5] = spec
        .split(':')
        .collect::<Vec<_>>()
        .try_into()
        .expect("expected host:port:user:password:database");
    let source = Source {
        kind,
        host: host.into(),
        port: port.into(),
        user: user.into(),
        database: database.into(),
        ..Source::default()
    };
    let host = plugin::bundled(kind);
    let open = |usage| {
        plugin::open_session(
            &host.client(),
            Path::new(""),
            &source,
            true,
            || Some(password.to_owned()),
            usage,
        )
    };
    let mut writer = open(plugin::SessionUse::Queries).expect("test database session");
    let mut reader = open(plugin::SessionUse::Catalog).expect("test catalog session");
    let table = TableName {
        schema: (kind == Kind::Postgres).then(|| "public".into()),
        name: "neruvik'148 żółć".into(),
    };
    let table_sql = table.quoted(kind);
    let column = "Who’s there?";
    let drop = format!("DROP TABLE IF EXISTS {table_sql}");
    rows(writer.as_mut(), &drop);
    rows(
        writer.as_mut(),
        &format!(
            "CREATE TABLE {table_sql} ({} TEXT)",
            quote_identifier(column, kind)
        ),
    );
    let tables: Vec<_> = rows(reader.as_mut(), &Fetch::Tables.sql(kind))
        .into_iter()
        .filter_map(TableName::from_row)
        .collect();
    let columns = rows(reader.as_mut(), &Fetch::Columns(table.clone()).sql(kind));
    rows(writer.as_mut(), &drop);
    assert!(tables.contains(&table), "{table:?} missing in {tables:?}");
    assert_eq!(columns, [vec![Some(column.into())]]);
}

fn rows(connection: &mut dyn driver::Connection, sql: &str) -> Vec<driver::Row> {
    let mut rows = Vec::new();
    connection.begin();
    connection
        .stream(
            sql,
            &mut driver::Pager::new(super::ROW_LIMIT, &mut |page| {
                rows.extend(page.rows);
                driver::Next::Stop
            }),
        )
        .unwrap_or_else(|error| panic!("{sql}: {error}"));
    rows
}
