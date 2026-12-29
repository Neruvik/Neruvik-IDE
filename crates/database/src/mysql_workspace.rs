use super::{Mysql, message, text};
use crate::protocol::{CellChange, MysqlOperation, MysqlReply, MysqlResult, MysqlWorkspace};
use mysql::prelude::Queryable;
use mysql::{Params, TxOpts, Value};

const RESULT_LIMIT: usize = 5000;
const BYTE_LIMIT: usize = 3_000_000;

pub(crate) fn workspace(request: MysqlWorkspace) -> Result<MysqlReply, String> {
    let MysqlWorkspace {
        source,
        password,
        operation,
    } = request;
    if source.read_only && !matches!(operation, MysqlOperation::Read(_)) {
        return Err("This MySQL source is read-only.".into());
    }
    let mut mysql = Mysql::connect(&source, password.as_deref())?;
    match operation {
        MysqlOperation::Read(queries) => {
            let mut connection = mysql
                .connection
                .start_transaction(
                    TxOpts::default().set_access_mode(Some(mysql::AccessMode::ReadOnly)),
                )
                .map_err(|error| message(&error))?;
            let tables = queries
                .iter()
                .map(|sql| read(&mut connection, sql))
                .collect::<Result<_, _>>()?;
            connection.rollback().map_err(|error| message(&error))?;
            Ok(MysqlReply::Results(tables))
        }
        MysqlOperation::Statement(sql) => {
            mysql
                .connection
                .exec_drop(sql, ())
                .map_err(|error| message(&error))?;
            Ok(MysqlReply::Results(Vec::new()))
        }
        MysqlOperation::Edit {
            schema,
            table,
            cells,
        } => edit(&mut mysql, &schema, &table, &cells),
    }
}

fn read(connection: &mut impl Queryable, sql: &str) -> Result<MysqlResult, String> {
    if !read_statement(sql) {
        return Err("The MySQL read session accepts one SELECT, SHOW, DESCRIBE or EXPLAIN statement without locking or output clauses.".into());
    }
    let result = connection
        .exec_iter(sql, ())
        .map_err(|error| message(&error))?;
    let columns = result
        .columns()
        .as_ref()
        .iter()
        .map(|col| col.name_str().into_owned())
        .collect();
    let mut rows = Vec::new();
    let mut bytes = 0;
    for row in result {
        let row: Vec<_> = row
            .map_err(|error| message(&error))?
            .unwrap()
            .into_iter()
            .map(cell_text)
            .collect();
        bytes += row.iter().flatten().map(String::len).sum::<usize>();
        if rows.len() == RESULT_LIMIT || bytes > BYTE_LIMIT {
            return Ok(MysqlResult {
                columns,
                rows,
                truncated: true,
            });
        }
        rows.push(row);
    }
    Ok(MysqlResult {
        columns,
        rows,
        truncated: false,
    })
}

fn cell_text(value: Value) -> Option<String> {
    match value {
        Value::Date(..) | Value::Time(..) => Some(value.as_sql(true).trim_matches('\'').to_owned()),
        value => text(value),
    }
}

fn read_statement(sql: &str) -> bool {
    let sql = sql.trim().strip_suffix(';').unwrap_or(sql.trim());
    let mut tokens = Vec::new();
    let mut bytes = sql.as_bytes().iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\'' | b'"' | b'`' => {
                if !skip_quoted(&mut bytes, byte) {
                    return false;
                }
            }
            b';' | b'#' | b'\\' => return false,
            b'/' if bytes.peek() == Some(&b'*') => return false,
            b'-' if bytes.peek() == Some(&b'-') => return false,
            b':' if bytes.peek() == Some(&b'=') => return false,
            word if word.is_ascii_alphabetic() || word == b'_' => {
                let mut token = String::from(char::from(word).to_ascii_uppercase());
                while let Some(next) =
                    bytes.next_if(|next| next.is_ascii_alphanumeric() || *next == b'_')
                {
                    token.push(char::from(next).to_ascii_uppercase());
                }
                tokens.push(token);
            }
            _ => {}
        }
    }
    matches!(
        tokens.first().map(String::as_str),
        Some("SELECT" | "SHOW" | "DESC" | "DESCRIBE" | "EXPLAIN" | "WITH")
    ) && !tokens.iter().any(|word| {
        matches!(
            word.as_str(),
            "INTO"
                | "LOCK"
                | "UPDATE"
                | "DELETE"
                | "INSERT"
                | "REPLACE"
                | "ANALYZE"
                | "GET_LOCK"
                | "RELEASE_LOCK"
        )
    })
}

fn skip_quoted(bytes: &mut std::iter::Peekable<impl Iterator<Item = u8>>, mark: u8) -> bool {
    while let Some(byte) = bytes.next() {
        // Backslash escapes depend on SQL mode. Keep the read grammar independent of it.
        if byte == b'\\' && mark != b'`' {
            return false;
        }
        if byte == mark && bytes.next_if_eq(&mark).is_none() {
            return true;
        }
    }
    false
}

fn identifier(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn edit(
    mysql: &mut Mysql,
    schema: &str,
    table: &str,
    cells: &[CellChange],
) -> Result<MysqlReply, String> {
    let mut connection = mysql
        .connection
        .start_transaction(TxOpts::default())
        .map_err(|error| message(&error))?;
    let qualified = format!("{}.{}", identifier(schema), identifier(table));
    for (index, cell) in cells.iter().enumerate() {
        let (predicate, values) = row_key(cell)?;
        let column = identifier(&cell.column);
        let sql = format!("SELECT {column} FROM {qualified} WHERE {predicate} FOR UPDATE");
        let row: Option<mysql::Row> = connection
            .exec_first(sql, values)
            .map_err(|error| message(&error))?;
        let Some(row) = row else {
            return Ok(MysqlReply::MissingRow);
        };
        let current = row.unwrap().into_iter().next().and_then(cell_text);
        if current != cell.original {
            return Ok(MysqlReply::Conflict {
                cell: index,
                current,
            });
        }
    }
    verify_table(&mut connection, schema, table, cells)?;
    for cell in cells {
        let (predicate, values) = row_key(cell)?;
        let Params::Positional(mut values) = values else {
            return Err("Missing row key.".into());
        };
        values.insert(0, cell.value.clone().map_or(Value::NULL, Value::from));
        let sql = format!(
            "UPDATE {qualified} SET {} = ? WHERE {predicate}",
            identifier(&cell.column)
        );
        connection
            .exec_drop(sql, values)
            .map_err(|error| message(&error))?;
    }
    connection.commit().map_err(|error| message(&error))?;
    Ok(MysqlReply::Results(Vec::new()))
}

fn verify_table(
    connection: &mut impl Queryable,
    schema: &str,
    table: &str,
    cells: &[CellChange],
) -> Result<(), String> {
    let engine: Option<String> = connection.exec_first(
        "SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND TABLE_TYPE = 'BASE TABLE'", (schema, table),
    ).map_err(|error| message(&error))?;
    let keys: Vec<String> = connection.exec(
        "SELECT COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND CONSTRAINT_NAME = 'PRIMARY' ORDER BY ORDINAL_POSITION", (schema, table),
    ).map_err(|error| message(&error))?;
    if engine.as_deref() != Some("InnoDB")
        || keys.is_empty()
        || cells.iter().any(|cell| {
            cell.key.iter().map(|(name, _)| name).ne(keys.iter()) || keys.contains(&cell.column)
        })
    {
        return Err("Editing requires an InnoDB table and its complete primary key.".into());
    }
    Ok(())
}

fn row_key(cell: &CellChange) -> Result<(String, Params), String> {
    if cell.key.is_empty() {
        return Err("Missing row key.".into());
    }
    let predicate = cell
        .key
        .iter()
        .map(|(name, _)| {
            let name = identifier(name);
            format!("{name} = ? AND CAST({name} AS BINARY) = CAST(? AS BINARY)")
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    let values = cell
        .key
        .iter()
        .flat_map(|(_, value)| [Value::from(value.as_str()), Value::from(value.as_str())])
        .collect();
    Ok((predicate, Params::Positional(values)))
}

#[cfg(test)]
mod tests {
    use super::read_statement;

    #[test]
    fn commits_edits_and_rechecks_conflicts_on_a_server() -> Result<(), String> {
        use super::{CellChange, Mysql, MysqlOperation, MysqlReply, MysqlWorkspace, workspace};
        use crate::{Kind, Source, Tls};
        use mysql::prelude::Queryable as _;
        let Ok(port) = std::env::var("NERUVIK_QA_MARKETPLACE_MYSQL_PORT") else {
            return Ok(());
        };
        let source = Source {
            kind: Kind::Mysql,
            host: "127.0.0.1".into(),
            port,
            user: "root".into(),
            database: "qa".into(),
            tls: Some(Tls::Disable),
            ..Source::default()
        };
        let mut other = Mysql::connect(&source, None)?;
        let table = format!("workspace_edits_{}", std::process::id());
        let Some(row) = other
            .connection
            .query_first::<String, _>("SELECT DATABASE()")
            .map_err(|error| error.to_string())?
        else {
            return Err("Missing server database".into());
        };
        other.connection.query_drop(format!("CREATE TABLE {table} (id BIGINT PRIMARY KEY, label VARCHAR(100), code VARCHAR(100)) ENGINE=InnoDB")).map_err(|error| error.to_string())?;
        let verified = (|| {
            other.connection.query_drop(format!("INSERT INTO {table} VALUES (9007199254740992, 'other', 'same'), (9007199254740993, 'original', 'same')")).map_err(|error| error.to_string())?;
            let edit = |cells| {
                workspace(MysqlWorkspace {
                    source: source.clone(),
                    password: None,
                    operation: MysqlOperation::Edit {
                        schema: row.clone(),
                        table: table.clone(),
                        cells,
                    },
                })
            };
            let change = |column: &str, before: &str, after: Option<&str>| CellChange {
                key: vec![("id".into(), "9007199254740993".into())],
                column: column.into(),
                original: Some(before.into()),
                value: after.map(str::to_owned),
            };
            let conflict = edit(vec![
                change("code", "same", None),
                change("label", "stale", Some("new")),
            ])?;
            assert!(
                matches!(conflict, MysqlReply::Conflict { cell: 1, current: Some(value) } if value == "original")
            );
            assert!(matches!(
                edit(vec![
                    change("label", "original", Some("new")),
                    change("code", "same", None)
                ])?,
                MysqlReply::Results(_)
            ));
            let values: Vec<(i64, String, Option<String>)> = other
                .connection
                .query(format!("SELECT id, label, code FROM {table} ORDER BY id"))
                .map_err(|error| error.to_string())?;
            assert_eq!(
                values,
                [
                    (9_007_199_254_740_992, "other".into(), Some("same".into())),
                    (9_007_199_254_740_993, "new".into(), None)
                ]
            );
            let source = Source {
                read_only: true,
                ..source.clone()
            };
            let denied = workspace(MysqlWorkspace {
                source,
                password: None,
                operation: MysqlOperation::Statement(format!("DELETE FROM {table}")),
            });
            assert!(denied.is_err());
            Ok(())
        })();
        other
            .connection
            .query_drop(format!("DROP TABLE {table}"))
            .map_err(|error| error.to_string())?;
        verified
    }

    #[test]
    fn read_console_rejects_writes_and_multiple_statements() {
        assert!(read_statement(
            "WITH rows AS (SELECT 1) SELECT * FROM rows;"
        ));
        for sql in [
            "SELECT 1; DELETE FROM t",
            "SELECT 1 INTO OUTFILE 'file'",
            "/*! DELETE FROM t */ SELECT 1",
            "SELECT id FROM t FOR UPDATE",
            "EXPLAIN ANALYZE SELECT 1",
        ] {
            assert!(!read_statement(sql), "{sql}");
        }
    }
}
