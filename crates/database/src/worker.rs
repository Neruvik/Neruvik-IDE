//! One isolated engine process with one actor and connection per open data source.
use crate::driver::{Canceller, Connection, Next, Page, Pager};
use crate::protocol::{self, Connect, Connected, Cursor, More, Query, Reply};
use crate::{Kind, open};
use neruvik_plugin_api::{BUSY, EXECUTION};
use neruvik_plugin_sdk::runtime::{self, Plugin, Request, error, result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, mpsc};

const MAX_SESSIONS: usize = 64;
const MAX_PAGE: usize = 5000;

/// Runs the native worker over stdio.
///
/// # Errors
/// Returns an error when the runtime or its protocol stream fails.
pub fn serve(kind: Kind) -> io::Result<()> {
    runtime::serve(
        &kind.identity(),
        &mut Engine {
            kind,
            sessions: BTreeMap::new(),
            #[cfg(feature = "mysql")]
            workspace: Arc::default(),
        },
    )
}

struct Engine {
    kind: Kind,
    sessions: BTreeMap<u64, Session>,
    #[cfg(feature = "mysql")]
    workspace: Arc<Mutex<bool>>,
}

struct Session {
    queue: mpsc::SyncSender<Call>,
    cancellation: Arc<Mutex<Cancellation>>,
}

#[derive(Default)]
struct Cancellation {
    canceller: Option<Canceller>,
    latest: u64,
    running: bool,
    queued: Option<u64>,
    closed: bool,
}

enum Call {
    Query(u64, Query),
    More(u64, More),
    Stop(u64, Cursor),
}

impl Plugin for Engine {
    fn initialize(&mut self, locale: &str) {
        rust_i18n::set_locale(locale);
    }

    fn request(&mut self, call: Request) -> io::Result<()> {
        let id = call.id;
        self.sessions
            .retain(|_, session| session.cancellation.lock().is_ok_and(|state| !state.closed));
        match call.method.as_str() {
            #[cfg(feature = "mysql")]
            protocol::MYSQL_WORKSPACE if self.kind == Kind::Mysql => {
                decode::<protocol::MysqlWorkspace>(&call, |request| {
                    self.mysql_workspace(id, request)
                })
            }
            protocol::CONNECT => decode::<Connect>(&call, |request| self.connect(id, request)),
            protocol::QUERY => decode::<Query>(&call, |query| {
                self.dispatch(query.cursor.session, id, Call::Query(id, query))
            }),
            protocol::MORE => decode::<More>(&call, |more| {
                self.dispatch(more.cursor.session, id, Call::More(id, more))
            }),
            protocol::STOP => decode::<Cursor>(&call, |cursor| {
                self.dispatch(cursor.session, id, Call::Stop(id, cursor))
            }),
            protocol::CANCEL => decode::<Cursor>(&call, |cursor| self.interrupt(id, cursor)),
            protocol::CLOSE => decode::<u64>(&call, |session| {
                self.sessions.remove(&session);
                result(id, &())
            }),
            _ => error(id, -32601, "Unknown database method"),
        }
    }

    fn shutdown(&mut self) -> io::Result<()> {
        self.sessions.clear();
        Ok(())
    }
}

impl Engine {
    #[cfg(feature = "mysql")]
    fn mysql_workspace(&self, id: u64, request: protocol::MysqlWorkspace) -> io::Result<()> {
        if request.source.kind != self.kind {
            return error(id, -32602, "Wrong database engine");
        }
        let busy = Arc::clone(&self.workspace);
        let mut running = busy
            .lock()
            .map_err(|_| io::Error::other("MySQL workspace poisoned"))?;
        if *running {
            return error(id, BUSY, "MySQL workspace is busy");
        }
        *running = true;
        drop(running);
        std::thread::spawn(move || {
            let response = crate::mysql::workspace(request);
            if let Ok(mut running) = busy.lock() {
                *running = false;
            }
            match response {
                Ok(response) => {
                    reply(id, &response);
                }
                Err(message) => {
                    let _ = error(id, EXECUTION, &message);
                }
            }
        });
        Ok(())
    }

    fn connect(&mut self, id: u64, request: Connect) -> io::Result<()> {
        if request.source.kind != self.kind {
            return error(id, -32602, "Wrong database engine");
        }
        if self.sessions.len() >= MAX_SESSIONS || self.sessions.contains_key(&request.session) {
            return error(id, BUSY, "Database session unavailable");
        }
        let session = request.session;
        let (queue, inbox) = mpsc::sync_channel(2);
        let cancellation = Arc::new(Mutex::new(Cancellation::default()));
        let state = Arc::clone(&cancellation);
        if std::thread::Builder::new()
            .name("database-session".into())
            .spawn(move || {
                run(id, request, &inbox, &state);
                if let Ok(mut state) = state.lock() {
                    state.closed = true;
                }
            })
            .is_err()
        {
            return error(id, BUSY, "Could not start database session");
        }
        self.sessions.insert(
            session,
            Session {
                queue,
                cancellation,
            },
        );
        Ok(())
    }

    fn dispatch(&self, session: u64, id: u64, call: Call) -> io::Result<()> {
        let Some(link) = self.sessions.get(&session) else {
            return error(id, EXECUTION, "Database session closed");
        };
        match link.queue.try_send(call) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => error(id, BUSY, "Database session is busy"),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                error(id, EXECUTION, "Database session closed")
            }
        }
    }

    fn interrupt(&self, id: u64, cursor: Cursor) -> io::Result<()> {
        let Some(link) = self.sessions.get(&cursor.session) else {
            return result(id, &());
        };
        let mut state = link
            .cancellation
            .lock()
            .map_err(|_| io::Error::other("database session poisoned"))?;
        if cursor.operation > state.latest {
            state.queued = Some(cursor.operation);
        }
        if state.running
            && state.latest == cursor.operation
            && let Some(cancel) = state.canceller.clone()
        {
            drop(state);
            std::thread::spawn(move || match cancel() {
                Ok(()) => {
                    reply(id, &());
                }
                Err(message) => {
                    let _ = error(id, EXECUTION, &message);
                }
            });
            return Ok(());
        }
        result(id, &())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let cancel = self.cancellation.lock().ok().and_then(|mut state| {
            state.closed = true;
            state.running.then(|| state.canceller.clone()).flatten()
        });
        if let Some(cancel) = cancel {
            std::thread::spawn(move || {
                let _ = cancel();
            });
        }
    }
}

fn run(id: u64, request: Connect, inbox: &mpsc::Receiver<Call>, state: &Mutex<Cancellation>) {
    let source = request.source;
    let mut connection = match open(&request.root, &source, || request.password) {
        Ok(connection) => connection,
        Err(message) => {
            let _ = error(id, EXECUTION, &message);
            return;
        }
    };
    if let Ok(mut state) = state.lock() {
        if state.closed {
            return;
        }
        state.canceller = Some(connection.canceller());
    }
    reply(
        id,
        &Connected {
            version: connection.version(),
            reusable_after_cancel: connection.reusable_after_cancel(),
        },
    );
    while let Ok(call) = inbox.recv() {
        match call {
            Call::Query(id, query) => {
                if !query_operation(connection.as_mut(), id, &query, inbox, state) {
                    break;
                }
            }
            Call::More(id, _) | Call::Stop(id, _) => {
                let _ = error(id, EXECUTION, "Database result closed");
            }
        }
    }
}

fn query_operation(
    connection: &mut dyn Connection,
    id: u64,
    query: &Query,
    inbox: &mpsc::Receiver<Call>,
    state: &Mutex<Cancellation>,
) -> bool {
    connection.begin();
    if let Ok(mut state) = state.lock() {
        if state.closed || query.cursor.operation <= state.latest {
            return false;
        }
        state.latest = query.cursor.operation;
        if state.queued.take() == Some(state.latest) {
            reply(
                id,
                &Reply::Failed {
                    message: t!("database.error.interrupted").into_owned(),
                    usable: true,
                },
            );
            return true;
        }
        state.running = true;
    }
    let mut current = Some(id);
    let mut final_page = None;
    let mut deliver = |page: Page<'_>| {
        let wire = Reply::Page {
            columns: page.columns.to_vec(),
            rows: page.rows,
            last: page.last,
        };
        if page.last {
            final_page = Some(wire);
            return Next::Stop;
        }
        let Some(id) = current.take() else {
            return Next::Stop;
        };
        if !reply(id, &wire) {
            return Next::Stop;
        }
        loop {
            let Ok(command) = inbox.recv() else {
                return Next::Stop;
            };
            match command {
                Call::More(id, more) if more.cursor.operation == query.cursor.operation => {
                    current = Some(id);
                    return Next::More(more.rows.clamp(1, MAX_PAGE));
                }
                Call::Stop(id, cursor) if cursor.operation == query.cursor.operation => {
                    current = Some(id);
                    return Next::Stop;
                }
                Call::More(id, _) | Call::Stop(id, _) | Call::Query(id, _) => {
                    let _ = error(id, BUSY, "Database result is already open");
                }
            }
        }
    };
    let outcome = connection.stream(
        &query.sql,
        &mut Pager::new(query.rows.clamp(1, MAX_PAGE), &mut deliver),
    );
    let usable = !connection.retired() && (outcome.is_ok() || connection.alive());
    if let Ok(mut state) = state.lock() {
        state.running = false;
    }
    if let Some(id) = current {
        let wire = match outcome {
            Ok(()) => final_page.unwrap_or(Reply::End { usable }),
            Err(message) => Reply::Failed { message, usable },
        };
        return reply(id, &wire) && usable;
    }
    false
}

fn reply(id: u64, value: &impl Serialize) -> bool {
    match result(id, value) {
        Ok(()) => true,
        Err(failure) if failure.kind() == io::ErrorKind::InvalidData => {
            let _ = error(id, EXECUTION, "Database reply exceeds the frame limit");
            false
        }
        Err(_) => std::process::exit(1),
    }
}

fn decode<T: DeserializeOwned>(
    request: &Request,
    handle: impl FnOnce(T) -> io::Result<()>,
) -> io::Result<()> {
    match request.params() {
        Ok(params) => handle(params),
        Err(_) => error(request.id, -32602, "Invalid database parameters"),
    }
}
