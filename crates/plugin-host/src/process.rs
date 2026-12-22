use crate::{BundledPlugin, Error, Outgoing, STARTUP, Session, Status, install::Installation};
use neruvik_plugin_api::{
    Identity, Initialize, MAX_IN_FLIGHT, Reply, ReplyPayload, frame, write_call,
};
use std::io::{self, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);
const EXECUTABLE_BUSY_GRACE: Duration = Duration::from_millis(200);
const INITIALIZE: u64 = 1;
const SHUTDOWN: u64 = 2;

pub(super) fn run(
    session: &Arc<Session>,
    install: Installation,
    plugin: &BundledPlugin,
    locale: String,
    outgoing: mpsc::Receiver<Outgoing>,
) -> Error {
    match run_child(session, install, plugin, locale, outgoing) {
        Ok(()) => Error::Stopped,
        Err(error) => error,
    }
}

fn run_child(
    session: &Arc<Session>,
    install: Installation,
    plugin: &BundledPlugin,
    locale: String,
    outgoing: mpsc::Receiver<Outgoing>,
) -> Result<(), Error> {
    if session.stopped() {
        return Ok(());
    }
    let mut child = Reap(start_child(&install.executable, plugin.environment)?);
    let incoming = pipes(&mut child.0, session, outgoing)?;
    let mut initialize = Vec::new();
    write_call(
        &mut initialize,
        Some(INITIALIZE),
        "initialize",
        Some(&Initialize {
            identity: plugin.identity.clone(),
            locale,
        }),
    )
    .map_err(|_| Error::Startup)?;
    session
        .outbox
        .try_send(Outgoing::Control(initialize))
        .map_err(|_| Error::Startup)?;
    if !handshake(session, &incoming, &plugin.identity)? {
        return Ok(());
    }
    {
        let mut runtime = session.runtime.lock().map_err(|_| Error::Failed)?;
        if !runtime.stop {
            runtime.status = Status::Running {
                version: install.manifest.version,
                pid: child.0.id(),
            };
            session.changed.notify_all();
        }
    }
    while !session.stopped() {
        if let Some(Reply { id, payload, .. }) = receive(&incoming, POLL)? {
            session.reply(id, payload);
        }
    }
    shutdown(session, &incoming, &mut child.0);
    Ok(())
}

fn start_child(binary: &Path, environment: &[&str]) -> Result<Child, Error> {
    let mut command = Command::new(binary);
    command.env_clear();
    for key in environment {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
        .current_dir(binary.parent().ok_or(Error::Installation)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let deadline = Instant::now() + EXECUTABLE_BUSY_GRACE;
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            // A concurrent spawn can briefly inherit the open file during installation.
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(POLL);
            }
            Err(_) => return Err(Error::Startup),
        }
    }
}

fn pipes(
    child: &mut Child,
    session: &Arc<Session>,
    outgoing: mpsc::Receiver<Outgoing>,
) -> Result<mpsc::Receiver<Result<Reply, Error>>, Error> {
    let stdout = child.stdout.take().ok_or(Error::Startup)?;
    let stdin = child.stdin.take().ok_or(Error::Startup)?;
    let mut stderr = child.stderr.take().ok_or(Error::Startup)?;
    let (tx, incoming) = mpsc::sync_channel(MAX_IN_FLIGHT + 2);
    thread("plugin-stderr", move || {
        // Worker diagnostics can contain secrets. Drain them without retaining any bytes.
        let _ = io::copy(&mut stderr, &mut io::sink());
    })?;
    let replies = tx.clone();
    thread("plugin-reader", move || {
        read(BufReader::new(stdout), &replies);
    })?;
    let session = Arc::downgrade(session);
    thread("plugin-writer", move || {
        let result = write(stdin, &outgoing, &session, |id| {
            session.upgrade().is_some_and(|session| {
                session
                    .runtime
                    .lock()
                    .is_ok_and(|runtime| runtime.pending.contains_key(&id))
            })
        });
        if result.is_err() {
            let _ = tx.send(Err(Error::Failed));
        }
    })?;
    Ok(incoming)
}

fn thread(name: &str, run: impl FnOnce() + Send + 'static) -> Result<(), Error> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(run)
        .map(|_| ())
        .map_err(|_| Error::Startup)
}

fn write(
    mut stdin: ChildStdin,
    outgoing: &mpsc::Receiver<Outgoing>,
    session: &std::sync::Weak<Session>,
    active: impl Fn(u64) -> bool,
) -> io::Result<()> {
    loop {
        let message = match outgoing.recv_timeout(POLL) {
            Ok(message) => message,
            Err(mpsc::RecvTimeoutError::Timeout)
                if session.upgrade().is_some_and(|session| {
                    session.runtime.lock().is_ok_and(|runtime| !runtime.reaped)
                }) =>
            {
                continue;
            }
            Err(_) => break,
        };
        let bytes = match message {
            Outgoing::Request(id, bytes) if active(id) => bytes,
            Outgoing::Request(..) => continue,
            Outgoing::Control(bytes) => bytes,
        };
        stdin.write_all(&bytes)?;
    }
    Ok(())
}

fn read(mut stdout: impl io::BufRead, tx: &mpsc::SyncSender<Result<Reply, Error>>) {
    loop {
        let reply = frame::read(&mut stdout)
            .ok()
            .flatten()
            .and_then(|body| serde_json::from_slice::<Reply>(&body).ok())
            .filter(|reply| reply.jsonrpc == "2.0")
            .ok_or(Error::Failed);
        let failed = reply.is_err();
        if tx.send(reply).is_err() || failed {
            break;
        }
    }
}

fn receive(
    incoming: &mpsc::Receiver<Result<Reply, Error>>,
    timeout: Duration,
) -> Result<Option<Reply>, Error> {
    match incoming.recv_timeout(timeout) {
        Ok(reply) => reply.map(Some),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::Failed),
    }
}

fn handshake(
    session: &Session,
    incoming: &mpsc::Receiver<Result<Reply, Error>>,
    expected: &Identity,
) -> Result<bool, Error> {
    let deadline = Instant::now() + STARTUP;
    while !session.stopped() && Instant::now() < deadline {
        if let Some(Reply {
            id: INITIALIZE,
            payload,
            ..
        }) = receive(incoming, POLL)?
        {
            if let ReplyPayload::Result(value) = payload
                && serde_json::from_value::<Identity>(value)
                    .as_ref()
                    .is_ok_and(|identity| identity == expected)
            {
                return Ok(true);
            }
            return Err(Error::Incompatible);
        }
    }
    if session.stopped() {
        Ok(false)
    } else {
        Err(Error::Startup)
    }
}

fn shutdown(session: &Session, incoming: &mpsc::Receiver<Result<Reply, Error>>, child: &mut Child) {
    crate::lifecycle::shutdown(
        |method| control(session, (method == "shutdown").then_some(SHUTDOWN), method),
        |deadline| {
            while Instant::now() < deadline {
                match receive(incoming, POLL) {
                    Ok(Some(Reply { id: SHUTDOWN, .. })) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        },
        |deadline| {
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
        },
    );
}

fn control(session: &Session, id: Option<u64>, method: &str) -> bool {
    let mut bytes = Vec::new();
    write_call(&mut bytes, id, method, None::<&()>).is_ok()
        && session.outbox.try_send(Outgoing::Control(bytes)).is_ok()
}

struct Reap(Child);

impl Drop for Reap {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
