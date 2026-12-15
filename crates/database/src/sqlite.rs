//! SQLite through the bundled library: no client program needed.

use super::driver::{Canceller, Connection, Pager, Row};
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::types::ValueRef;
use rusqlite::{Batch, ErrorCode};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The name SQLite gives a database held in memory instead of a file.
const MEMORY: &str = ":memory:";
/// Virtual machine steps between two checks for a cancel request.
const PROGRESS_STEPS: i32 = 1000;

pub struct Sqlite {
    connection: rusqlite::Connection,
    /// Set by the canceller, cleared when the next operation begins. `sqlite3_interrupt`
    /// alone misses a statement that had not started when it was called.
    cancelled: Arc<AtomicBool>,
}

impl Sqlite {
    /// Opens the database file, relative to the project root, creating it like `sqlite3` does;
    /// `:memory:` opens a database that lives only as long as the connection.
    /// # Errors
    /// Returns the SQLite error if the path is invalid or the file cannot be opened.
    pub fn open(root: &Path, path: &str) -> Result<Self, String> {
        let path = path.trim();
        if path.is_empty() {
            return Err(t!("database.error.sqlite_path_missing").into_owned());
        }
        let opened = if path == MEMORY {
            rusqlite::Connection::open_in_memory()
        } else {
            rusqlite::Connection::open(root.join(path))
        };
        let connection = opened.map_err(|error| {
            t!("database.error.sqlite_open", path = path, error = error).into_owned()
        })?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        let mut sqlite = Self {
            connection,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        sqlite.watch(PROGRESS_STEPS)?;
        Ok(sqlite)
    }

    /// Looks for a cancel request every `steps` virtual machine steps.
    fn watch(&mut self, steps: i32) -> Result<(), String> {
        let flag = Arc::clone(&self.cancelled);
        self.connection
            .progress_handler(steps, Some(move || flag.load(Ordering::Relaxed)))
            .map_err(|error| error.to_string())
    }
}

/// Whether a script may change the database, judged by its words: a false alarm only
/// costs speed. Ending a transaction counts, as it is where pending writes are committed.
fn may_write(sql: &str) -> bool {
    sql.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|word| {
            matches!(
                word,
                "insert"
                    | "update"
                    | "delete"
                    | "replace"
                    | "create"
                    | "drop"
                    | "alter"
                    | "vacuum"
                    | "attach"
                    | "pragma"
                    | "reindex"
                    | "analyze"
                    | "commit"
                    | "end"
                    | "release"
                    | "rollback"
                    | "savepoint"
            )
        })
}

fn message(error: &rusqlite::Error) -> String {
    match error.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => t!("database.error.interrupted").into_owned(),
        _ => error.to_string(),
    }
}

/// A value as the `sqlite3` shell shows it, with blobs in hex.
fn text(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(format!("{number:?}")),
        ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => {
            let mut hex = String::from("x'");
            for byte in bytes {
                hex.push_str(&format!("{byte:02x}"));
            }
            hex.push('\'');
            Some(hex)
        }
    }
}

impl Connection for Sqlite {
    fn version(&mut self) -> Option<String> {
        Some(rusqlite::version().to_owned())
    }

    fn canceller(&self) -> Canceller {
        let handle = self.connection.get_interrupt_handle();
        let cancelled = Arc::clone(&self.cancelled);
        Arc::new(move || {
            cancelled.store(true, Ordering::Relaxed);
            handle.interrupt();
            Ok(())
        })
    }

    fn begin(&mut self) {
        self.cancelled.store(false, Ordering::Relaxed);
    }

    fn stream(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String> {
        // A short write finishes between two looks at the cancel request, which come
        // every `PROGRESS_STEPS` steps: look at every step while a script may write.
        // That slows reads down, so they keep the coarse interval.
        let careful = may_write(sql);
        if careful {
            self.watch(1)?;
        }
        let result = self.run(sql, pager);
        if careful {
            self.watch(PROGRESS_STEPS)?;
        }
        result
    }

    fn alive(&mut self) -> bool {
        true
    }

    /// `sqlite3_interrupt` acts in this process and only on statements that run when it
    /// is called; the next statement starts with the interruption cleared.
    fn reusable_after_cancel(&self) -> bool {
        true
    }
}

impl Sqlite {
    fn run(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String> {
        let mut batch = Batch::new(&self.connection, sql);
        // `sqlite3_interrupt` misses a statement that has not started, and the progress
        // hook looks only every `PROGRESS_STEPS` steps, so a short write could commit
        // after a cancel: look at the request before each statement is stepped.
        let interrupted = || t!("database.error.interrupted").into_owned();
        while let Some(mut statement) = batch.next().map_err(|e| message(&e))? {
            if self.cancelled.load(Ordering::Relaxed) {
                return Err(interrupted());
            }
            let count = statement.column_count();
            let columns = statement.column_names().map(str::to_owned).collect();
            let shown = pager.begin(columns);
            let mut rows = statement.raw_query();
            while let Some(row) = rows.next().map_err(|e| message(&e))? {
                if !shown {
                    continue;
                }
                let values: Row = (0..count)
                    .map(|index| row.get_ref(index).map(text))
                    .collect::<Result<_, _>>()
                    .map_err(|e| message(&e))?;
                if !pager.row(values) {
                    return Ok(());
                }
            }
            if shown {
                pager.end();
            }
        }
        pager.finish();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::driver::{Next, Page};
    use super::*;

    fn collect(sqlite: &mut Sqlite, sql: &str) -> Result<(Vec<String>, Vec<Row>), String> {
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        let mut sink = |page: Page<'_>| {
            columns = page.columns.to_vec();
            rows.extend(page.rows);
            Next::More(2)
        };
        sqlite.stream(sql, &mut Pager::new(2, &mut sink))?;
        Ok((columns, rows))
    }

    #[test]
    fn scripts_run_and_show_the_first_result_with_nulls() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        let script = "CREATE TABLE items(id INTEGER, name TEXT, price REAL, data BLOB);
            INSERT INTO items VALUES (1, 'a, \"b\"', 1.5, x'00ff'), (2, NULL, 3.0, NULL), (3, 'zażółć', NULL, NULL);
            SELECT * FROM items ORDER BY id;
            UPDATE items SET name = 'after' WHERE id = 1;";
        let (columns, rows) = collect(&mut sqlite, script).expect("script");
        assert_eq!(columns, ["id", "name", "price", "data"]);
        let text = |value: &str| Some(value.to_owned());
        assert_eq!(
            rows,
            [
                vec![text("1"), text("a, \"b\""), text("1.5"), text("x'00ff'")],
                vec![text("2"), None, text("3.0"), None],
                vec![text("3"), text("zażółć"), None, None],
            ]
        );
        let (_, rows) =
            collect(&mut sqlite, "SELECT name FROM items WHERE id = 1").expect("select");
        assert_eq!(
            rows,
            [vec![text("after")]],
            "statements after the shown result run"
        );
        assert!(sqlite.version().is_some_and(|v| v.starts_with('3')));
        let error = collect(&mut sqlite, "SELECT * FROM missing").expect_err("missing table");
        assert!(error.contains("missing"), "{error}");
    }

    #[test]
    fn a_stopped_query_leaves_the_connection_usable() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        let mut pages = 0;
        let mut sink = |_: Page<'_>| {
            pages += 1;
            Next::Stop
        };
        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
        sqlite
            .stream(sql, &mut Pager::new(5, &mut sink))
            .expect("endless query stops after the first page");
        assert_eq!(pages, 1);
        let (_, rows) = collect(&mut sqlite, "SELECT 1").expect("next query");
        assert_eq!(rows, [vec![Some("1".to_owned())]]);
    }

    #[test]
    fn a_running_query_can_be_interrupted() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        let cancel = sqlite.canceller();
        let (done, outcome) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
            let _ = done.send(collect(&mut sqlite, sql));
        });
        // SQLite ignores an interruption that arrives before the statement starts, so
        // keep interrupting until the query ends, and give up if it never does.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let result = loop {
            assert_eq!(cancel(), Ok(()));
            match outcome.recv_timeout(Duration::from_millis(20)) {
                Ok(result) => break result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "the query was not interrupted"
                    );
                }
                Err(error) => panic!("{error}"),
            }
        };
        assert_eq!(
            result.expect_err("interrupted"),
            t!("database.error.interrupted")
        );
    }

    /// PR #45 review: a cancel that arrives before the statement starts still stops it,
    /// and the next operation starts clear.
    #[test]
    fn a_cancel_before_the_statement_starts_stops_it() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        assert_eq!(sqlite.canceller()(), Ok(()));
        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        let error = collect(&mut sqlite, sql).expect_err("interrupted");
        assert_eq!(error, t!("database.error.interrupted"));
        sqlite.begin();
        let (_, rows) = collect(&mut sqlite, "SELECT 1").expect("next operation");
        assert_eq!(rows, [vec![Some("1".to_owned())]]);
    }

    /// PR #45 review: a single-row write finishes within one progress interval, so a
    /// cancel that came first must be seen before the statement is stepped.
    #[test]
    fn a_cancelled_short_write_changes_nothing() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        collect(&mut sqlite, "CREATE TABLE t(x)").expect("create");
        sqlite.begin();
        assert_eq!(sqlite.canceller()(), Ok(()));
        let error = collect(&mut sqlite, "INSERT INTO t VALUES (1)").expect_err("interrupted");
        assert_eq!(error, t!("database.error.interrupted"));
        sqlite.begin();
        let (_, rows) = collect(&mut sqlite, "SELECT count(*) FROM t").expect("count");
        assert_eq!(
            rows,
            [vec![Some("0".to_owned())]],
            "the row was not written"
        );
    }

    /// PR #45 review: a cancel that lands after the check before the first step, which
    /// the test simulates by setting the flag and stepping the statement directly, stops
    /// a short write, as the progress hook looks at every step while a script may write.
    #[test]
    fn a_short_write_sees_a_cancel_that_came_after_the_check() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        collect(&mut sqlite, "CREATE TABLE t(x)").expect("create");
        assert!(may_write("insert into t values (1)") && !may_write("SELECT 1"));
        for sql in ["COMMIT", "end transaction", "RELEASE s", "ROLLBACK"] {
            assert!(may_write(sql), "{sql}");
        }
        assert!(
            !may_write("SELECT legend, spend FROM t"),
            "whole words only"
        );
        sqlite.watch(1).expect("watch");
        sqlite.cancelled.store(true, Ordering::Relaxed);
        let error = sqlite
            .connection
            .execute("INSERT INTO t VALUES (1)", [])
            .expect_err("interrupted");
        assert_eq!(message(&error), t!("database.error.interrupted"));
        sqlite.begin();
        let (_, rows) = collect(&mut sqlite, "SELECT count(*) FROM t").expect("count");
        assert_eq!(
            rows,
            [vec![Some("0".to_owned())]],
            "the row was not written"
        );
    }

    /// PR #45 review: a `COMMIT` issued on its own finishes within one progress
    /// interval too, so a cancel that came after the check stops it as well.
    #[test]
    fn a_commit_sees_a_cancel_that_came_after_the_check() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), "app.db").expect("open");
        collect(
            &mut sqlite,
            "CREATE TABLE t(x); BEGIN; INSERT INTO t VALUES (1)",
        )
        .expect("open");
        sqlite.watch(1).expect("watch");
        sqlite.cancelled.store(true, Ordering::Relaxed);
        let error = sqlite
            .connection
            .execute_batch("COMMIT")
            .expect_err("interrupted");
        assert_eq!(message(&error), t!("database.error.interrupted"));
        sqlite.begin();
        collect(&mut sqlite, "ROLLBACK").expect("rollback");
        let (_, rows) = collect(&mut sqlite, "SELECT count(*) FROM t").expect("count");
        assert_eq!(rows, [vec![Some("0".to_owned())]], "nothing was committed");
    }

    /// PR #45 review: `:memory:` is a database in memory, not a file in the project.
    #[test]
    fn memory_opens_no_file() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut sqlite = Sqlite::open(temp.path(), " :memory: ").expect("open");
        let (_, rows) = collect(
            &mut sqlite,
            "CREATE TABLE t(x); INSERT INTO t VALUES (1); SELECT x FROM t",
        )
        .expect("script");
        assert_eq!(rows, [vec![Some("1".to_owned())]]);
        let files = std::fs::read_dir(temp.path()).expect("project").count();
        assert_eq!(files, 0, "no file is created in the project");
    }

    #[test]
    fn an_empty_path_is_refused() {
        assert!(Sqlite::open(Path::new("/"), " ").is_err());
    }
}
