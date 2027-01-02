//! The way to the worker of the debugger, `neruvik-debugger`, which has the adapter and the program.

use crate::{Context, native_plugins, workspace};
use neruvik_debugger::{ACT, Act, Action, END, NEXT, START, Start, Started, Tool, Update};
use neruvik_plugin_host::{Client, Effect, Error, Host, RequestOptions, Status};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// An adapter starts soon, and what the person does is passed on at once.
const WAIT: Duration = Duration::from_secs(30);
/// A program can stand at a breakpoint for a long time. Nothing is lost when the wait is over
/// while nothing is new.
const NEXT_WAIT: Duration = Duration::from_hours(24 * 365);
/// How long the worker before may take to end.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long an adapter may take to notice that its worker is gone.
const GRACE: Duration = Duration::from_millis(500);

pub(crate) fn host() -> Host {
    match native_plugins::qa_directory() {
        Some(directory) => {
            Host::installed_bundled_at(native_plugins::debugger_registration(), directory)
        }
        None => native_plugins::bundled(native_plugins::debugger_registration(), true),
    }
}

pub(super) enum Told {
    Update(Box<Update>),
    /// The adapter did not start.
    Refused(String),
    /// The worker is gone, and the program with it.
    Failed(Error),
}

/// A session in the worker. It ends when this is dropped.
pub(super) struct Link {
    /// Tests have no worker behind it.
    acts: Sender<(u64, Action)>,
    pub told: Receiver<Told>,
    /// How many actions were sent.
    pub sent: u64,
}

fn options(timeout: Duration) -> RequestOptions<'static> {
    RequestOptions {
        locale: "en",
        timeout,
        // Nothing is asked twice.
        effect: Effect::ReadOnly,
    }
}

impl Link {
    /// Starts a session. The directory is removed after it.
    pub(super) fn start(
        host: &mut Host,
        start: Start,
        scratch: Option<TempDir>,
        ctx: &Context,
    ) -> Self {
        if matches!(host.status(), Status::Failed(_)) {
            host.restart();
        }
        let (client, ctx) = (host.client(), ctx.clone());
        let (acts, wanted) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || {
            let tell = |told| {
                let _ = tell.send(told);
                ctx.request_repaint();
            };
            match started(&client, &start) {
                Ok(started) => run(&client, (start.session, started), &wanted, &tell),
                Err(Error::Backend(reason)) => tell(Told::Refused(reason)),
                Err(error) => tell(Told::Failed(error)),
            }
            drop(scratch);
        });
        Self {
            acts,
            told,
            sent: 0,
        }
    }

    /// One without a worker.
    #[cfg(test)]
    pub(super) fn silent() -> Self {
        Self {
            acts: mpsc::channel().0,
            told: mpsc::channel().1,
            sent: 0,
        }
    }

    pub(super) fn send(&mut self, action: Action) {
        self.sent += 1;
        let _ = self.acts.send((self.sent, action));
    }
}

/// Starts the adapter, once the worker before is gone.
fn started(client: &Client, start: &Start) -> Result<Started, Error> {
    let end = Instant::now() + PATIENCE;
    loop {
        match client.invoke(START, start, options(WAIT)) {
            Err(Error::Stopping | Error::Busy) if Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            answer => return answer,
        }
    }
}

/// Passes actions on until nobody has any, and what is new until the session is over.
fn run(
    client: &Client,
    (session, started): (u64, Started),
    wanted: &Receiver<(u64, Action)>,
    tell: &(impl Fn(Told) + Sync),
) {
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let error = loop {
                match client.invoke::<Update>(NEXT, &session, options(NEXT_WAIT)) {
                    Ok(update) if update.ended => return,
                    Ok(update) => tell(Told::Update(Box::new(update))),
                    Err(Error::Timeout) => {}
                    Err(error) => break error,
                }
            };
            if let Some(adapter) = started.adapter {
                std::thread::sleep(GRACE);
                workspace::kill_group(adapter);
            }
            tell(Told::Failed(error));
        });
        for (number, action) in wanted {
            let act = Act {
                session,
                number,
                action,
            };
            // When the worker is gone, the other thread says so.
            let _ = client.invoke::<()>(ACT, &act, options(WAIT));
        }
        let _ = client.invoke::<()>(END, &session, options(WAIT));
    });
}

/// The program of an adapter as the editor starts programs. The worker has no variables of its
/// own.
pub(super) fn tool(
    command: &[String],
    variables: BTreeMap<String, String>,
    directory: PathBuf,
) -> Tool {
    let (program, arguments) = command
        .split_first()
        .map_or(("", command), |(program, rest)| (program, rest));
    let found = workspace::tool(program);
    let text = |text: &std::ffi::OsStr| text.to_string_lossy().into_owned();
    let mut all: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    for (name, value) in found.get_envs() {
        if let Some(value) = value {
            put(&mut all, text(name), text(value));
        }
    }
    for (name, value) in variables {
        put(&mut all, name, value);
    }
    Tool {
        command: std::iter::once(text(found.get_program()))
            .chain(arguments.iter().cloned())
            .collect(),
        variables: all,
        directory,
    }
}

/// Windows has one variable for `PATH` and `Path`.
fn put(variables: &mut BTreeMap<String, String>, name: String, value: String) {
    if cfg!(windows) {
        variables.retain(|other, _| !other.eq_ignore_ascii_case(&name));
    }
    variables.insert(name, value);
}
