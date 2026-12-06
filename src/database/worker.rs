//! One thread per data source keeps its connection open and serves its queries,
//! so a result can be read page by page without running the query again.

use super::driver::{Canceller, Connection, Next, Page, Pager, Row};
use std::sync::mpsc::{self, Receiver, Sender};

/// What the interface asks the worker for.
#[derive(Debug)]
pub enum Command {
    /// Run a script and send its first page of up to `want` rows.
    Query { id: u64, sql: String, want: usize },
    /// Read the next page of the open result.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the result panel asks for more pages in the next change"
        )
    )]
    More(usize),
    /// Close the open result.
    Stop,
}

/// What the worker reports back.
pub enum Event {
    Connected {
        version: Option<String>,
        cancel: Canceller,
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
    loop {
        let command = match pending.take() {
            Some(command) => command,
            None => match inbox.recv() {
                Ok(command) => command,
                Err(_) => return,
            },
        };
        // Pages and stops for a result that is already closed need nothing.
        let Command::Query { id, sql, want } = command else {
            continue;
        };
        let open = match connection.as_mut() {
            Some(open) => open,
            None => match connect() {
                Ok(mut opened) => {
                    send(Event::Connected {
                        version: opened.version(),
                        cancel: opened.canceller(),
                    });
                    connection.insert(opened)
                }
                Err(error) => {
                    send(Event::Failed { id, error });
                    continue;
                }
            },
        };
        let mut sink = |page: Page<'_>| answer(id, page, inbox, send, &mut pending);
        if let Err(error) = open.stream(&sql, &mut Pager::new(want, &mut sink)) {
            if !open.alive() {
                connection = None;
            }
            send(Event::Failed { id, error });
        }
    }
}

/// Sends a page and waits for what to do with the rest of the result.
fn answer(
    id: u64,
    page: Page<'_>,
    inbox: &Receiver<Command>,
    send: &dyn Fn(Event) -> bool,
    pending: &mut Option<Command>,
) -> Next {
    let last = page.last;
    let delivered = send(Event::Page {
        id,
        columns: page.columns.to_vec(),
        rows: page.rows,
        last,
    });
    if last || !delivered {
        return Next::Stop;
    }
    match inbox.recv() {
        Ok(Command::More(count)) => Next::More(count),
        Ok(Command::Stop) | Err(_) => Next::Stop,
        Ok(query @ Command::Query { .. }) => {
            *pending = Some(query);
            Next::Stop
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
        send(Command::More(10));
        assert_eq!(page(&worker), (1, 10, false));
        send(Command::More(10));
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
