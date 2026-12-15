//! One thread per data source keeps its connection open and serves its queries,
//! so a result can be read page by page without running the query again.

use super::csv::{Export, Fate};
use super::driver::{Canceller, Connection, Next, Page, Pager, Row};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How often a shutdown repeats its cancel while the statement runs on, and how often at
/// most: a request that reaches a session before the statement starts finds nothing to
/// stop.
#[cfg(not(test))]
const SHUTDOWN_RETRY: Duration = Duration::from_millis(100);
#[cfg(not(test))]
const SHUTDOWN_ATTEMPTS: u32 = 300;
#[cfg(test)]
const SHUTDOWN_RETRY: Duration = Duration::from_millis(10);
#[cfg(test)]
const SHUTDOWN_ATTEMPTS: u32 = 20;

/// Rows read at a time while an export streams to its file.
const EXPORT_PAGE: usize = 5000;

/// What the interface asks the worker for.
pub enum Command {
    /// Run a script and send its first page of up to `want` rows.
    Query { id: u64, sql: String, want: usize },
    /// Send the next page of up to `count` rows of the open result.
    More { id: u64, count: usize },
    /// Write the rest of the open result to a file that already holds the rows shown.
    /// A cancel that wins `stop` before the file is put in place abandons the export.
    Export {
        id: u64,
        export: Export,
        stop: Arc<Fate>,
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
    /// Interruptions the driver is still sending, outside the lock.
    sending: u32,
    /// The interface dropped the worker: start nothing, interrupt what runs.
    closed: bool,
    /// Interrupts the statement of the current connection.
    canceller: Option<Canceller>,
    /// Told why a shutdown could not interrupt the statement, after the worker is gone.
    on_failure: Option<Failure>,
}

type Failure = Arc<dyn Fn(Shutdown) + Send + Sync>;

/// How a shutdown failed to stop the statement of a worker.
#[derive(Debug, PartialEq, Eq)]
pub enum Shutdown {
    /// The cancel request could not be sent.
    NotSent(String),
    /// Requests were accepted, but the statement still runs.
    Unconfirmed,
}

#[derive(Default)]
struct Shared {
    operations: Mutex<Operations>,
    /// Signalled when an interruption has been sent.
    sent: Condvar,
}

type Running = Arc<Shared>;

fn operations(running: &Running) -> MutexGuard<'_, Operations> {
    running
        .operations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn closed(running: &Running) -> bool {
    operations(running).closed
}

/// Sends an interruption the caller has already counted in `sending`. The driver may
/// wait on the network, so the lock is not held meanwhile.
fn send_cancel(running: &Running, cancel: &Canceller) -> Result<(), String> {
    let result = cancel();
    operations(running).sending -= 1;
    running.sent.notify_all();
    result
}

/// Waits until no interruption is being sent, so that a late one cannot reach the
/// next statement of a connection that is used again.
fn settle(running: &Running) {
    let mut ops = operations(running);
    while ops.sending > 0 {
        ops = running
            .sent
            .wait(ops)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Marks operation `id` as running, or gives false when it was cancelled while queued.
fn start(running: &Running, id: u64) -> bool {
    let mut ops = operations(running);
    if ops.closed {
        return false;
    }
    ops.started = ops.started.max(id);
    match ops.queued {
        Some(queued) if queued == id => {
            ops.queued = None;
            return false;
        }
        Some(queued) if queued < id => ops.queued = None,
        _ => {}
    }
    ops.running = Some(id);
    ops.dispatched = false;
    true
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
    /// if it is still queued, and does nothing once it has ended. A connection that was
    /// asked to interrupt is not used again until the request has been sent, unless the
    /// driver says a late request is harmless, so it cannot stop the next query.
    ///
    /// # Errors
    ///
    /// Why the driver could not send the interruption.
    pub fn cancel(&self, id: u64) -> Result<(), String> {
        let mut ops = operations(&self.running);
        if ops.running != Some(id) {
            if id > ops.started {
                ops.queued = Some(id);
            }
            return Ok(());
        }
        ops.dispatched = true;
        ops.sending += 1;
        drop(ops);
        send_cancel(&self.running, &self.cancel)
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
    /// Sets who hears why a shutdown could not interrupt a running statement. The
    /// handler outlives the worker, which is gone by then.
    pub fn on_shutdown_failure(&self, handler: impl Fn(Shutdown) + Send + Sync + 'static) {
        operations(&self.running).on_failure = Some(Arc::new(handler));
    }
}

impl Drop for Worker {
    /// Shuts the worker down: it starts no query, even one that waits for its
    /// connection, and the statement it runs is interrupted on a thread of its own, as
    /// the worker sees its channel close only between pages. The request is repeated
    /// until the statement ends, as one that arrives before the statement starts, in
    /// the moment after the worker marked it running, would be lost.
    fn drop(&mut self) {
        let (cancel, id, report) = {
            let mut ops = operations(&self.running);
            ops.closed = true;
            let cancel = ops.canceller.clone().zip(ops.running);
            if cancel.is_some() {
                ops.dispatched = true;
                ops.sending += 1;
            }
            let report = ops.on_failure.clone();
            match cancel {
                Some((cancel, id)) => (Some(cancel), id, report),
                None => (None, 0, report),
            }
        };
        let Some(cancel) = cancel else {
            return;
        };
        let running = Arc::clone(&self.running);
        std::thread::spawn(move || {
            let mut result = Ok(());
            for _ in 0..SHUTDOWN_ATTEMPTS {
                result = cancel();
                std::thread::sleep(SHUTDOWN_RETRY);
                if operations(&running).running != Some(id) {
                    break;
                }
            }
            let still_running = operations(&running).running == Some(id);
            operations(&running).sending -= 1;
            running.sent.notify_all();
            // Either the statement ended, or the user is told that it may still run: a
            // request the server accepted but did not act on is not a stopped statement.
            let failure = match result {
                Err(error) => Some(Shutdown::NotSent(error)),
                Ok(()) if still_running => Some(Shutdown::Unconfirmed),
                Ok(()) => None,
            };
            if let (Some(error), Some(report)) = (failure, report) {
                report(error);
            }
        });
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

/// Serves queries until the interface drops its end of the channel.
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
                    let cancel = opened.canceller();
                    operations(running).canceller = Some(Arc::clone(&cancel));
                    send(Event::Connected {
                        version: opened.version(),
                        cancel: Cancel {
                            cancel,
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
            running,
            export: None,
            error: None,
        };
        open.begin();
        // Waits for a cancel request in flight, which then sees the new operation.
        if !start(running, id) {
            send(Event::Failed {
                id,
                error: t!("database.error.interrupted").into_owned(),
            });
            continue;
        }
        // Shut down between the start and the statement: send nothing to the server.
        let result = if closed(running) {
            Err(t!("database.error.interrupted").into_owned())
        } else {
            open.stream(&sql, &mut Pager::new(want, &mut |page| session.page(page)))
        };
        // A server may act on an interruption after the statement it was meant for has
        // ended, and stop the next one: a connection asked to interrupt is not reused.
        let dispatched = end(running);
        let interrupted = dispatched && !open.reusable_after_cancel();
        if dispatched && !interrupted {
            settle(running);
        }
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
    running: &'a Running,
    /// The export file and what decides whether it is put in place.
    export: Option<(Export, Arc<Fate>)>,
    /// Why the export stopped the query.
    error: Option<String>,
}

impl Session<'_> {
    fn page(&mut self, page: Page<'_>) -> Next {
        if let Some((export, stop)) = self.export.as_mut() {
            // Checked before every page, the last one too: a cancel before the file is
            // put in place abandons it, a later one finds the export done.
            if stop.cancelled() || closed(self.running) {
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
            if let Some((export, stop)) = self.export.take() {
                let path = export.path().to_path_buf();
                let result = export.finish(&stop).map(|rows| (path, rows));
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

#[cfg(all(test, feature = "sqlite"))]
pub(crate) mod tests {
    use super::super::sqlite::Sqlite;
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
            stop: Arc::default(),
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
            stop: Arc::default(),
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
        let stop = Arc::new(Fate::default());
        stop.cancel();
        assert!(send(Command::Export {
            id: 1,
            export,
            stop,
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

    /// Waits until the worker thread has ended and dropped its connection factory.
    fn ended(token: &Arc<()>) -> bool {
        for _ in 0..100 {
            if Arc::strong_count(token) == 1 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// PR #45 review: a source saved while its worker connects must not run the query
    /// the worker already holds, even though no cancel handle exists yet.
    #[test]
    fn a_worker_dropped_while_connecting_runs_nothing() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let token = Arc::new(());
        let held = Arc::clone(&token);
        let (release, wait) = mpsc::channel::<()>();
        let worker = spawn(
            Box::new(move || {
                let _ = &held;
                let _ = wait.recv();
                Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)
            }),
            || {},
        );
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        assert!(
            worker
                .commands
                .send(Command::Query {
                    id: 1,
                    sql: endless.into(),
                    want: 1
                })
                .is_ok()
        );
        std::thread::sleep(Duration::from_millis(200));
        drop(worker);
        release.send(()).expect("worker waits");
        assert!(ended(&token), "the endless query never started");
    }

    /// PR #45 review: dropping the worker interrupts the statement it runs.
    #[test]
    fn a_dropped_worker_interrupts_its_running_query() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path().to_path_buf();
        let token = Arc::new(());
        let held = Arc::clone(&token);
        let worker = spawn(
            Box::new(move || {
                let _ = &held;
                Ok(Box::new(Sqlite::open(&root, "app.db")?) as Box<dyn Connection>)
            }),
            || {},
        );
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        assert!(
            worker
                .commands
                .send(Command::Query {
                    id: 1,
                    sql: endless.into(),
                    want: 1
                })
                .is_ok()
        );
        assert!(matches!(
            worker.events.recv_timeout(Duration::from_secs(10)),
            Ok(Event::Connected { .. })
        ));
        std::thread::sleep(Duration::from_millis(200));
        drop(worker);
        assert!(ended(&token), "the running query was interrupted");
    }

    /// A connection whose statement runs until a cancel works, which is the third one.
    struct Stubborn {
        entered: Arc<AtomicBool>,
        stopped: Arc<AtomicBool>,
        cancels: Arc<AtomicUsize>,
        works_on: usize,
        fails: bool,
    }

    impl Connection for Stubborn {
        fn version(&mut self) -> Option<String> {
            None
        }

        fn canceller(&self) -> Canceller {
            let (stopped, cancels) = (Arc::clone(&self.stopped), Arc::clone(&self.cancels));
            let (works_on, fails) = (self.works_on, self.fails);
            Arc::new(move || {
                if cancels.fetch_add(1, Ordering::SeqCst) + 1 >= works_on {
                    stopped.store(true, Ordering::SeqCst);
                }
                if fails {
                    Err("boom".to_owned())
                } else {
                    Ok(())
                }
            })
        }

        fn stream(&mut self, _sql: &str, _pager: &mut Pager<'_>) -> Result<(), String> {
            self.entered.store(true, Ordering::SeqCst);
            while !self.stopped.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        }

        fn alive(&mut self) -> bool {
            true
        }
    }

    /// Starts a worker over a `Stubborn` connection that runs a statement.
    pub(crate) fn stubborn(
        works_on: usize,
        fails: bool,
    ) -> (Worker, Arc<AtomicUsize>, Arc<()>, Arc<AtomicBool>) {
        let cancels = Arc::new(AtomicUsize::new(0));
        let token = Arc::new(());
        let stopped = Arc::new(AtomicBool::new(false));
        let entered = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&entered);
        let (counter, held, stop) = (
            Arc::clone(&cancels),
            Arc::clone(&token),
            Arc::clone(&stopped),
        );
        let worker = spawn(
            Box::new(move || {
                let _ = &held;
                Ok(Box::new(Stubborn {
                    entered: Arc::clone(&signal),
                    stopped: Arc::clone(&stop),
                    cancels: Arc::clone(&counter),
                    works_on,
                    fails,
                }) as Box<dyn Connection>)
            }),
            || {},
        );
        let query = Command::Query {
            id: 1,
            sql: "wait".into(),
            want: 1,
        };
        assert!(worker.commands.send(query).is_ok());
        assert!(matches!(
            worker.events.recv_timeout(Duration::from_secs(10)),
            Ok(Event::Connected { .. })
        ));
        // The statement runs once the connection's `stream` is entered.
        let waited = std::time::Instant::now();
        while !entered.load(Ordering::SeqCst) {
            assert!(waited.elapsed() < Duration::from_secs(10), "never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        (worker, cancels, token, stopped)
    }

    /// PR #45 review: a cancel that reaches the server before the statement starts is
    /// lost, so a shutdown repeats it until the statement ends.
    #[test]
    fn a_shutdown_repeats_its_cancel_until_the_statement_ends() {
        let (worker, cancels, token, _) = stubborn(3, false);
        drop(worker);
        assert!(ended(&token), "the statement ended after repeated cancels");
        assert!(cancels.load(Ordering::SeqCst) >= 3);
    }

    /// PR #45 review: a cancel a shutdown could not send reaches the user.
    #[test]
    fn a_failed_shutdown_cancel_is_reported() {
        let (worker, _cancels, _token, _) = stubborn(1, true);
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        worker.on_shutdown_failure(move |error| {
            let _ = sender.lock().expect("lock").send(error);
        });
        drop(worker);
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)),
            Ok(Shutdown::NotSent("boom".to_owned()))
        );
    }

    /// PR #45 review: cancels the server accepts but does not act on, as it would for a
    /// session that has not started the statement, end in a report, not in silence.
    #[test]
    fn a_shutdown_that_cannot_stop_the_statement_says_so() {
        let (worker, cancels, token, stopped) = stubborn(usize::MAX, false);
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        worker.on_shutdown_failure(move |error| {
            let _ = sender.lock().expect("lock").send(error);
        });
        drop(worker);
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)),
            Ok(Shutdown::Unconfirmed)
        );
        assert_eq!(
            cancels.load(Ordering::SeqCst),
            SHUTDOWN_ATTEMPTS as usize,
            "every attempt was made"
        );
        stopped.store(true, Ordering::SeqCst);
        assert!(ended(&token));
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
