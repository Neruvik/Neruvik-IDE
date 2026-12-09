//! One thread per data source keeps its connection open and serves its queries,
//! so a result can be read page by page without running the query again.

use super::csv::Export;
use super::driver::{Canceller, Connection, Next, Page, Pager, Row};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

/// Rows read at a time while an export streams to its file.
const EXPORT_PAGE: usize = 5000;

/// What the interface asks the worker for.
pub enum Command {
    /// Run a script and send its first page of up to `want` rows.
    Query { id: u64, sql: String, want: usize },
    /// Send the next page of up to `count` rows of the open result.
    More { id: u64, count: usize },
    /// Write the rest of the open result to a file that already holds the rows shown.
    /// Setting `stop` before the file is put in place abandons the export.
    Export {
        id: u64,
        export: Export,
        stop: Arc<AtomicBool>,
    },
    /// Close the open result.
    Stop,
}

/// What the worker reports back.
pub enum Event {
    Connected {
        version: Option<String>,
        cancel: Cancel,
    },
    Page {
        id: u64,
        columns: Vec<String>,
        rows: Vec<Row>,
        last: bool,
    },
    Failed {
        id: u64,
        error: String,
    },
    /// The export ended, and the result with it: the file and its row count, or why not.
    Exported {
        id: u64,
        result: Result<(PathBuf, u64), String>,
    },
}

/// The operations of a worker, shared with its cancel handle. An operation is a query
/// with its pages and export; ids grow with every query.
#[derive(Default)]
struct Operations {
    /// The operation the connection runs.
    running: Option<u64>,
    /// The newest operation the worker has started.
    started: u64,
    /// A cancel that arrived before its operation started.
    queued: Option<u64>,
    /// The driver was asked to interrupt the running operation.
    dispatched: bool,
    /// The interface dropped the worker: start nothing more.
    closed: bool,
}

/// Whether the worker may run an operation it is about to start.
#[derive(Debug, PartialEq, Eq)]
enum Start {
    Run,
    /// A cancel for it arrived before it started.
    Cancelled,
    /// The interface dropped the worker.
    Closed,
}

type Running = Arc<Mutex<Operations>>;

fn operations(running: &Running) -> std::sync::MutexGuard<'_, Operations> {
    running.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks operation `id` as running, unless it was cancelled while queued or the worker
/// was closed.
fn start(running: &Running, id: u64) -> Start {
    let mut ops = operations(running);
    if ops.closed {
        return Start::Closed;
    }
    ops.started = ops.started.max(id);
    match ops.queued {
        Some(queued) if queued == id => {
            ops.queued = None;
            return Start::Cancelled;
        }
        Some(queued) if queued < id => ops.queued = None,
        _ => {}
    }
    ops.running = Some(id);
    ops.dispatched = false;
    Start::Run
}

/// Marks the running operation as ended; true when the driver was asked to interrupt it.
fn end(running: &Running) -> bool {
    let mut ops = operations(running);
    ops.running = None;
    std::mem::take(&mut ops.dispatched)
}

/// Interrupts one operation of a worker, never the one after it.
#[derive(Clone)]
pub struct Cancel {
    cancel: Canceller,
    running: Running,
}

impl Cancel {
    /// Interrupts operation `id` if the connection runs it, cancels it before it starts
    /// if it is still queued, and does nothing once it has ended. The worker starts no
    /// other operation until this returns, so a request that arrives late cannot stop
    /// the next query.
    ///
    /// # Errors
    ///
    /// Why the driver could not send the interruption.
    pub fn cancel(&self, id: u64) -> Result<(), String> {
        let mut ops = operations(&self.running);
        if ops.running == Some(id) {
            ops.dispatched = true;
            (self.cancel)()
        } else {
            if id > ops.started {
                ops.queued = Some(id);
            }
            Ok(())
        }
    }
}

/// Opens a connection; called again after the previous one broke.
pub type Connect = Box<dyn Fn() -> Result<Box<dyn Connection>, String> + Send>;

pub struct Worker {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    running: Running,
}

impl Worker {
    /// Tells the thread to start no operation any more, so that a query it receives
    /// or connects for after the interface dropped it does not run. The operation it
    /// runs is left to a cancel; see [`Worker::cancel_handle`].
    pub fn close(&self) {
        operations(&self.running).closed = true;
    }

    /// The cancel handle, taken from the events when the interface has not read the
    /// `Connected` event yet; `None` before the worker has connected.
    pub fn cancel_handle(&self) -> Option<Cancel> {
        self.events.try_iter().find_map(|event| match event {
            Event::Connected { cancel, .. } => Some(cancel),
            _ => None,
        })
    }
}

/// Starts the thread; `wake` repaints the interface after each event.
pub fn spawn(connect: Connect, wake: impl Fn() + Send + 'static) -> Worker {
    let (commands, inbox) = mpsc::channel();
    let (outbox, events) = mpsc::channel();
    let running = Running::default();
    let shared = Arc::clone(&running);
    std::thread::spawn(move || {
        serve(&connect, &inbox, &shared, &|event| {
            let sent = outbox.send(event).is_ok();
            wake();
            sent
        });
    });
    Worker {
        commands,
        events,
        running,
    }
}

/// Serves queries until the interface drops its end of the channel or closes the worker.
fn serve(
    connect: &Connect,
    inbox: &Receiver<Command>,
    running: &Running,
    send: &dyn Fn(Event) -> bool,
) {
    let mut connection: Option<Box<dyn Connection>> = None;
    let mut pending = None;
    loop {
        let command = match pending.take() {
            Some(command) => command,
            None => match inbox.recv() {
                Ok(command) => command,
                Err(_) => return,
            },
        };
        if operations(running).closed {
            return;
        }
        let (id, sql, want) = match command {
            Command::Query { id, sql, want } => (id, sql, want),
            // The result these ask about has already ended.
            Command::More { id, .. } => {
                send(Event::Failed {
                    id,
                    error: t!("database.error.result_closed").into_owned(),
                });
                continue;
            }
            Command::Export { id, .. } => {
                send(Event::Exported {
                    id,
                    result: Err(t!("database.error.result_closed").into_owned()),
                });
                continue;
            }
            Command::Stop => continue,
        };
        let open = match connection.as_mut() {
            Some(open) => open,
            None => match connect() {
                Ok(mut opened) => {
                    send(Event::Connected {
                        version: opened.version(),
                        cancel: Cancel {
                            cancel: opened.canceller(),
                            running: Arc::clone(running),
                        },
                    });
                    connection.insert(opened)
                }
                Err(error) => {
                    send(Event::Failed { id, error });
                    continue;
                }
            },
        };
        let mut session = Session {
            id,
            inbox,
            send,
            pending: &mut pending,
            export: None,
            error: None,
        };
        open.begin();
        // Waits for a cancel request in flight, which then sees the new operation.
        match start(running, id) {
            Start::Run => {}
            Start::Cancelled => {
                send(Event::Failed {
                    id,
                    error: t!("database.error.interrupted").into_owned(),
                });
                continue;
            }
            Start::Closed => return,
        }
        let result = open.stream(&sql, &mut Pager::new(want, &mut |page| session.page(page)));
        // A server may act on an interruption after the statement it was meant for has
        // ended, and stop the next one: a connection asked to interrupt is not reused.
        let interrupted = end(running) && !open.reusable_after_cancel();
        let Session { export, error, .. } = session;
        if interrupted || open.retired() || (result.is_err() && !open.alive()) {
            connection = None;
        }
        match (result, export) {
            (Ok(()), None) => {}
            (Err(error), None) => {
                send(Event::Failed { id, error });
            }
            (result, Some(export)) => {
                // Dropping the export removes the unfinished file before anyone hears of it.
                drop(export);
                let error = result
                    .err()
                    .or(error)
                    .unwrap_or_else(|| t!("database.error.export_interrupted").into_owned());
                send(Event::Exported {
                    id,
                    result: Err(error),
                });
            }
        }
    }
}

/// One query being served: its pages go to the interface or to an export file.
struct Session<'a> {
    id: u64,
    inbox: &'a Receiver<Command>,
    send: &'a dyn Fn(Event) -> bool,
    pending: &'a mut Option<Command>,
    /// The export file and the flag that abandons it.
    export: Option<(Export, Arc<AtomicBool>)>,
    /// Why the export stopped the query.
    error: Option<String>,
}

impl Session<'_> {
    fn page(&mut self, page: Page<'_>) -> Next {
        if let Some((export, stop)) = self.export.as_mut() {
            // Checked before every page, the last one too: a cancel before the file is
            // put in place abandons it, a later one finds the export done.
            if stop.load(Ordering::Relaxed) {
                self.error = Some(t!("database.error.interrupted").into_owned());
                return Next::Stop;
            }
            if let Err(error) = export.rows(&page.rows) {
                self.error = Some(error);
                return Next::Stop;
            }
            if !page.last {
                return Next::More(EXPORT_PAGE);
            }
            if let Some((export, _)) = self.export.take() {
                let path = export.path().to_path_buf();
                let result = export.finish().map(|rows| (path, rows));
                (self.send)(Event::Exported {
                    id: self.id,
                    result,
                });
            }
            return Next::Stop;
        }
        let last = page.last;
        let delivered = (self.send)(Event::Page {
            id: self.id,
            columns: page.columns.to_vec(),
            rows: page.rows,
            last,
        });
        if last || !delivered {
            return Next::Stop;
        }
        match self.inbox.recv() {
            Ok(Command::More { id, count }) if id == self.id => Next::More(count),
            Ok(Command::Export { id, export, stop }) if id == self.id => {
                self.export = Some((export, stop));
                Next::More(EXPORT_PAGE)
            }
            Ok(Command::Stop) | Err(_) => Next::Stop,
            // A new query, or a request about an older result: close this one first.
            Ok(other) => {
                *self.pending = Some(other);
                Next::Stop
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::sqlite::Sqlite;
    use super::*;
    use std::time::Duration;

    fn page(worker: &Worker) -> (u64, usize, bool) {
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Page { id, rows, last, .. }) => (id, rows.len(), last),
            Ok(Event::Failed { error, .. }) => panic!("{error}"),
            Ok(Event::Connected { .. }) => page(worker),
            Ok(Event::Exported { .. }) => panic!("no export was asked for"),
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn a_result_is_read_in_pages_and_replaced_by_the_next_query() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let worker = spawn(
            Box::new(move || Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)),
            || {},
        );
        let count = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 25) SELECT i FROM n";
        let send = |command| worker.commands.send(command).expect("worker runs");
        send(Command::Query {
            id: 1,
            sql: count.into(),
            want: 10,
        });
        assert_eq!(page(&worker), (1, 10, false));
        send(Command::More { id: 1, count: 10 });
        assert_eq!(page(&worker), (1, 10, false));
        send(Command::More { id: 1, count: 10 });
        assert_eq!(page(&worker), (1, 5, true));
        send(Command::Query {
            id: 2,
            sql: count.into(),
            want: 10,
        });
        assert_eq!(page(&worker), (2, 10, false));
        send(Command::Query {
            id: 3,
            sql: "SELECT 1".into(),
            want: 10,
        });
        assert_eq!(
            page(&worker),
            (3, 1, true),
            "a new query closes the open result"
        );
        send(Command::Query {
            id: 4,
            sql: "SELECT * FROM missing".into(),
            want: 10,
        });
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Failed { id, error }) => {
                assert_eq!((id, error.contains("missing")), (4, true));
            }
            _ => panic!("the error is reported"),
        }
    }

    #[test]
    fn an_export_writes_the_shown_rows_and_the_rest_of_the_result() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let worker = spawn(
            Box::new(move || Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)),
            || {},
        );
        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 12345) SELECT i, NULL AS absent FROM n";
        let send = |command| worker.commands.send(command).is_ok();
        assert!(send(Command::Query {
            id: 1,
            sql: sql.into(),
            want: 3
        }));
        let shown = loop {
            match worker.events.recv_timeout(Duration::from_secs(10)) {
                Ok(Event::Page { columns, rows, .. }) => break (columns, rows),
                Ok(Event::Connected { .. }) => {}
                Ok(Event::Failed { error, .. }) => panic!("{error}"),
                _ => panic!("the first page arrives"),
            }
        };
        let path = temp.path().join("all.csv");
        let mut export = Export::create(&path, &shown.0).expect("create");
        export.rows(&shown.1).expect("shown rows");
        assert!(send(Command::Export {
            id: 1,
            export,
            stop: Arc::default()
        }));
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Exported {
                id: 1,
                result: Ok((written, rows)),
            }) => {
                assert_eq!((written, rows), (path.clone(), 12345));
            }
            _ => panic!("the export finishes"),
        }
        let text = std::fs::read_to_string(&path).expect("file");
        assert_eq!(text.lines().count(), 12346);
        assert!(
            text.starts_with("i,absent\r\n1,\r\n2,\r\n"),
            "{}",
            &text[..30]
        );
        assert!(text.ends_with("12345,\r\n"));
        assert!(send(Command::More { id: 1, count: 5 }));
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Failed { id: 1, error }) => {
                assert_eq!(error, t!("database.error.result_closed"));
            }
            _ => panic!("the exported result is closed"),
        }
    }

    #[test]
    fn a_cancelled_export_removes_its_file() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let worker = spawn(
            Box::new(move || Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)),
            || {},
        );
        let endless =
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
        let send = |command| worker.commands.send(command).is_ok();
        assert!(send(Command::Query {
            id: 1,
            sql: endless.into(),
            want: 1
        }));
        let mut cancel = None;
        let columns = loop {
            match worker.events.recv_timeout(Duration::from_secs(10)) {
                Ok(Event::Connected { cancel: handle, .. }) => cancel = Some(handle),
                Ok(Event::Page { columns, .. }) => break columns,
                _ => panic!("the first page arrives"),
            }
        };
        let path = temp.path().join("endless.csv");
        let export = Export::create(&path, &columns).expect("create");
        assert!(send(Command::Export {
            id: 1,
            export,
            stop: Arc::default()
        }));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(cancel.map(|cancel| cancel.cancel(1)), Some(Ok(())));
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Exported {
                id: 1,
                result: Err(error),
            }) => {
                assert_eq!(error, t!("database.error.interrupted"));
            }
            _ => panic!("the export reports the interruption"),
        }
        assert!(!path.exists());
    }

    /// PR #45 review: a cancel after the rows were read, before the file is put in
    /// place, abandons the export and leaves the destination as it was.
    #[test]
    fn a_stopped_export_is_not_put_in_place() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let worker = spawn(
            Box::new(move || Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)),
            || {},
        );
        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10) SELECT i FROM n";
        let send = |command| worker.commands.send(command).is_ok();
        assert!(send(Command::Query {
            id: 1,
            sql: sql.into(),
            want: 3
        }));
        assert_eq!(page(&worker), (1, 3, false));
        let path = temp.path().join("kept.csv");
        std::fs::write(&path, "before").expect("existing file");
        let export = Export::create(&path, &["i".to_owned()]).expect("create");
        assert!(send(Command::Export {
            id: 1,
            export,
            stop: Arc::new(AtomicBool::new(true)),
        }));
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Exported {
                id: 1,
                result: Err(error),
            }) => assert_eq!(error, t!("database.error.interrupted")),
            _ => panic!("the export reports the interruption"),
        }
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            Some("before")
        );
    }

    /// PR #45 review: a cancel for a query the worker has not started yet stops it
    /// when it starts, instead of succeeding without effect.
    #[test]
    fn a_cancel_for_a_queued_query_stops_it() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let worker = spawn(
            Box::new(move || Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)),
            || {},
        );
        let send = |command| worker.commands.send(command).is_ok();
        assert!(send(Command::Query {
            id: 1,
            sql: "SELECT 1".into(),
            want: 1
        }));
        let mut cancel = None;
        loop {
            match worker.events.recv_timeout(Duration::from_secs(10)) {
                Ok(Event::Connected { cancel: handle, .. }) => cancel = Some(handle),
                Ok(Event::Page {
                    id: 1, last: true, ..
                }) => break,
                _ => panic!("the first query ends"),
            }
        }
        let cancel = cancel.expect("connected");
        assert_eq!(cancel.cancel(1), Ok(()), "an ended query is left alone");
        assert_eq!(cancel.cancel(2), Ok(()));
        assert!(send(Command::Query {
            id: 2,
            sql: "SELECT 2".into(),
            want: 1
        }));
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Failed { id: 2, error }) => {
                assert_eq!(error, t!("database.error.interrupted"));
            }
            _ => panic!("the queued query is cancelled"),
        }
        assert!(send(Command::Query {
            id: 3,
            sql: "SELECT 3".into(),
            want: 1
        }));
        assert_eq!(page(&worker), (3, 1, true), "the next query runs");
    }

    /// PR #45 review: a worker closed while it connects runs nothing afterwards.
    #[test]
    fn a_worker_closed_while_connecting_runs_nothing() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let (release, wait) = mpsc::channel::<()>();
        let (connecting, started) = mpsc::channel::<()>();
        let gate = Mutex::new((connecting, wait));
        let worker = spawn(
            Box::new(move || {
                if let Ok(gate) = gate.lock() {
                    let _ = gate.0.send(());
                    let _ = gate.1.recv();
                }
                Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)
            }),
            || {},
        );
        worker
            .commands
            .send(Command::Query {
                id: 1,
                sql: "CREATE TABLE ran (id INTEGER)".into(),
                want: 1,
            })
            .expect("worker runs");
        started
            .recv_timeout(Duration::from_secs(10))
            .expect("the worker connects");
        worker.close();
        release.send(()).expect("connecting");
        loop {
            match worker.events.recv_timeout(Duration::from_secs(10)) {
                Ok(Event::Connected { .. }) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ => panic!("the closed worker ran the query or did not end"),
            }
        }
        let tables: i64 = rusqlite::Connection::open(temp.path().join("app.db"))
            .and_then(|db| {
                db.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'ran'",
                    [],
                    |row| row.get(0),
                )
            })
            .expect("database");
        assert_eq!(tables, 0);
    }

    #[test]
    fn connection_errors_fail_the_query() {
        let worker = spawn(Box::new(|| Err("brak serwera".to_owned())), || {});
        worker
            .commands
            .send(Command::Query {
                id: 7,
                sql: "SELECT 1".into(),
                want: 1,
            })
            .expect("worker runs");
        match worker.events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Failed { id, error }) => {
                assert_eq!((id, error.as_str()), (7, "brak serwera"));
            }
            _ => panic!("the connection error is reported"),
        }
    }
}
