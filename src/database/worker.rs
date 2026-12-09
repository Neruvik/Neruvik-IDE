//! One thread per data source keeps its connection open and serves its queries,
//! so a result can be read page by page without running the query again.

use super::csv::Export;
use super::driver::{Canceller, Connection, Next, Page, Pager, Row};
use std::path::PathBuf;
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
    Export { id: u64, export: Export },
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

/// The operation a worker's connection runs: a query with its pages and export.
type Running = Arc<Mutex<Option<u64>>>;

fn set_running(running: &Running, id: Option<u64>) {
    *running.lock().unwrap_or_else(PoisonError::into_inner) = id;
}

/// Interrupts one operation of a worker, never the one after it.
#[derive(Clone)]
pub struct Cancel {
    cancel: Canceller,
    running: Running,
}

impl Cancel {
    /// Interrupts operation `id` if the connection still runs it, and does nothing
    /// once it has ended. The worker starts no other operation until this returns,
    /// so a request that arrives late cannot stop the next query.
    ///
    /// # Errors
    ///
    /// Why the driver could not send the interruption.
    pub fn cancel(&self, id: u64) -> Result<(), String> {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if *running == Some(id) {
            (self.cancel)()
        } else {
            Ok(())
        }
    }
}

/// Opens a connection; called again after the previous one broke.
pub type Connect = Box<dyn Fn() -> Result<Box<dyn Connection>, String> + Send>;

pub struct Worker {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
}

/// Starts the thread; `wake` repaints the interface after each event.
pub fn spawn(connect: Connect, wake: impl Fn() + Send + 'static) -> Worker {
    let (commands, inbox) = mpsc::channel();
    let (outbox, events) = mpsc::channel();
    std::thread::spawn(move || {
        serve(&connect, &inbox, &|event| {
            let sent = outbox.send(event).is_ok();
            wake();
            sent
        });
    });
    Worker { commands, events }
}

/// Serves queries until the interface drops its end of the channel.
fn serve(connect: &Connect, inbox: &Receiver<Command>, send: &dyn Fn(Event) -> bool) {
    let mut connection: Option<Box<dyn Connection>> = None;
    let mut pending = None;
    let running = Running::default();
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
                    send(Event::Connected {
                        version: opened.version(),
                        cancel: Cancel {
                            cancel: opened.canceller(),
                            running: Arc::clone(&running),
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
        // Waits for a cancel request in flight, which then sees the new operation.
        set_running(&running, Some(id));
        let result = open.stream(&sql, &mut Pager::new(want, &mut |page| session.page(page)));
        set_running(&running, None);
        let Session { export, error, .. } = session;
        if result.is_err() && !open.alive() {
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
    export: Option<Export>,
    /// Why the export stopped the query.
    error: Option<String>,
}

impl Session<'_> {
    fn page(&mut self, page: Page<'_>) -> Next {
        if let Some(export) = self.export.as_mut() {
            if let Err(error) = export.rows(&page.rows) {
                self.error = Some(error);
                return Next::Stop;
            }
            if !page.last {
                return Next::More(EXPORT_PAGE);
            }
            if let Some(export) = self.export.take() {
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
            Ok(Command::Export { id, export }) if id == self.id => {
                self.export = Some(export);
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
        assert!(send(Command::Export { id: 1, export }));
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
        assert!(send(Command::Export { id: 1, export }));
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
