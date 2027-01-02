//! The plugins that provide kinds of run targets or debuggers, and calls to them.

use super::engine::Host as EngineHost;
use super::process::{self, Runnable};
use super::{Cancel, Launcher, Saved, Secrets, Typed};
use crate::native_plugins::{self, Shipped};
use neruvik_plugin_api::targets::{
    CHECK, COMMAND, Check, CheckRequest, CommandReply, CommandRequest, FORM, Form, FormRequest,
    KINDS, Kind, Kinds, KindsRequest, Outcome, PLACE, PlaceReply, PlaceRequest,
};
use neruvik_plugin_host::{Effect, Error as HostError, Host, RequestOptions, Status};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// A plugin only computes its answer, so this is long.
const CALL: Duration = Duration::from_secs(10);
/// How long to wait for a worker that is busy, or for the one before it to go away.
const PATIENCE: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(20);

/// Why a plugin did not answer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Error {
    Absent(Absence),
    /// It ended or answered nonsense, also when it was started again.
    Crashed,
    Installation(String),
    /// Its own message.
    Refused(String),
    Cancelled,
}

/// Why a plugin cannot be asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Absence {
    /// Not installed.
    Missing,
    Disabled,
    /// Installed from the Marketplace, but the person did not allow it to run yet.
    #[cfg_attr(
        not(feature = "marketplace"),
        expect(dead_code, reason = "only the Marketplace has plugins that wait")
    )]
    Waiting,
    /// Allowed to run, and it will in a moment.
    #[cfg_attr(
        not(feature = "marketplace"),
        expect(
            dead_code,
            reason = "only plugins of the Marketplace start with the project"
        )
    )]
    Starting,
    /// The person stopped it, or it did not start.
    #[cfg_attr(
        not(feature = "marketplace"),
        expect(
            dead_code,
            reason = "only plugins of the Marketplace start with the project"
        )
    )]
    Stopped,
}

impl Absence {
    /// The message, with the name of the plugin or of the kind it provides.
    pub(crate) fn message(self, name: &str) -> String {
        match self {
            Self::Missing => t!("targets.error.plugin_missing", name = name),
            Self::Disabled => t!("targets.error.plugin_disabled", name = name),
            Self::Waiting => t!("targets.error.plugin_waiting", name = name),
            Self::Starting => t!("targets.error.plugin_starting", name = name),
            Self::Stopped => t!("targets.error.plugin_stopped", name = name),
        }
        .into_owned()
    }

    /// The same for a card that has the name already.
    pub(crate) fn short(self) -> String {
        match self {
            Self::Missing => t!("targets.absence.missing"),
            Self::Disabled => t!("targets.absence.disabled"),
            Self::Waiting => t!("targets.absence.waiting"),
            Self::Starting => t!("targets.absence.starting"),
            Self::Stopped => t!("targets.absence.stopped"),
        }
        .into_owned()
    }
}

impl Error {
    pub(crate) fn message(&self, name: &str) -> String {
        match self {
            Self::Absent(absence) => absence.message(name),
            Self::Crashed => t!("targets.error.plugin_crashed", name = name).into_owned(),
            Self::Installation(message) | Self::Refused(message) => message.clone(),
            Self::Cancelled => t!("job.stopped").into_owned(),
        }
    }
}

/// A host that threads share. It starts the worker again after a crash.
pub(crate) type SharedHost = Arc<Mutex<Host>>;

fn lock(host: &SharedHost) -> MutexGuard<'_, Host> {
    host.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A plugin that can be asked.
#[derive(Clone)]
pub(crate) struct Plugin {
    pub id: String,
    pub name: String,
    /// None when it cannot be asked now.
    host: Result<SharedHost, Absence>,
}

impl Plugin {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && match (&self.host, &other.host) {
                (Ok(a), Ok(b)) => Arc::ptr_eq(a, b),
                (Err(a), Err(b)) => a == b,
                _ => false,
            }
    }

    /// Whether it can be asked now.
    pub(crate) fn absence(&self) -> Option<Absence> {
        self.host.as_ref().err().copied()
    }
}

/// The plugins as they are now. Clones share the running workers.
#[derive(Clone, Default)]
pub(crate) struct Plugins(Vec<Plugin>);

impl Plugins {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Plugin> {
        self.0.iter()
    }

    pub(crate) fn find(&self, id: &str) -> Option<&Plugin> {
        self.0.iter().find(|plugin| plugin.id == id)
    }

    /// Tells whether anything changed since these plugins were looked at.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().zip(&other.0).all(|(a, b)| a.same(b))
    }

    pub(crate) fn absence(&self, id: &str) -> Option<Absence> {
        self.find(id)
            .map_or(Some(Absence::Missing), Plugin::absence)
    }

    /// Why the plugin of a target cannot be asked, in words.
    pub(crate) fn problem(&self, saved: &Saved) -> Option<String> {
        let name = self
            .find(&saved.plugin)
            .map_or(saved.kind_name.as_str(), |plugin| &plugin.name);
        Some(self.absence(&saved.plugin)?.message(name))
    }

    pub(crate) fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        id: &str,
        method: &'static str,
        params: &impl Serialize,
        cancel: &Cancel,
    ) -> Result<T, Error> {
        let plugin = self.find(id).ok_or(Error::Absent(Absence::Missing))?;
        let host = plugin.host.clone().map_err(Error::Absent)?;
        let params = serde_json::to_value(params).map_err(|_| Error::Crashed)?;
        let (sender, reply) = mpsc::channel();
        // The call waits for the worker, so that the thread that asks can be cancelled.
        std::thread::spawn(move || {
            let _ = sender.send(ask(&host, method, &params));
        });
        loop {
            match reply.recv_timeout(PAUSE) {
                Ok(reply) => return reply,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Crashed),
                Err(mpsc::RecvTimeoutError::Timeout) if cancel.is_set() => {
                    return Err(Error::Cancelled);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// The kinds of targets of one plugin.
    pub(crate) fn kinds(&self, id: &str, cancel: &Cancel) -> Result<Vec<Kind>, Error> {
        let request = KindsRequest {
            locale: rust_i18n::locale().to_string(),
            os: Some(super::this_system().0),
        };
        let kinds: Kinds = self.call(id, KINDS, &request, cancel)?;
        checked(kinds, Kinds::is_valid).map(|kinds| kinds.kinds)
    }
}

/// Asks a worker. The calls are stateless, so one that died is started again and asked once more.
fn ask<T: DeserializeOwned>(
    host: &SharedHost,
    method: &str,
    params: &serde_json::Value,
) -> Result<T, Error> {
    let started = Instant::now();
    let (mut restarted, mut tries) = (false, 0);
    loop {
        tries += 1;
        let client = {
            let mut host = lock(host);
            if matches!(host.status(), Status::Failed(ref error) if crashed(error)) {
                if restarted {
                    return Err(Error::Crashed);
                }
                restarted = true;
                host.restart();
            }
            host.client()
        };
        let options = RequestOptions {
            locale: &rust_i18n::locale(),
            timeout: CALL,
            effect: Effect::ReadOnly,
        };
        match client.invoke(method, params, options) {
            Ok(reply) => return Ok(reply),
            Err(HostError::Backend(message)) => return Err(Error::Refused(message)),
            Err(HostError::Busy | HostError::Stopping) if started.elapsed() < PATIENCE => {
                std::thread::sleep(PAUSE);
            }
            // The worker of this client is gone. The next turn starts another one, or asks the one
            // that another thread started.
            Err(HostError::Failed | HostError::Startup | HostError::Stopped)
                if tries < TRIES && replaced(host, client.generation()) => {}
            Err(HostError::Failed | HostError::Startup) if !restarted && settled(host, started) => {
            }
            Err(HostError::Disabled | HostError::Stopped) => {
                return Err(Error::Absent(Absence::Disabled));
            }
            Err(HostError::Manifest(error)) => {
                return Err(Error::Installation(native_plugins::manifest_error(error)));
            }
            Err(HostError::Missing | HostError::Installation | HostError::Incompatible) => {
                return Err(Error::Installation(
                    t!("targets.error.plugin_installation").into_owned(),
                ));
            }
            Err(_) => return Err(Error::Crashed),
        }
    }
}

/// How many workers one call may meet.
const TRIES: usize = 4;

/// Whether the host was started again since the client of this generation was made.
fn replaced(host: &SharedHost, generation: u64) -> bool {
    lock(host).client().generation() != generation
}

fn crashed(error: &HostError) -> bool {
    matches!(error, HostError::Failed | HostError::Startup)
}

/// Waits a moment until the host knows that its worker died. False when it did not: then the
/// worker is there and answered with an error.
fn settled(host: &SharedHost, started: Instant) -> bool {
    let limit = Instant::now() + Duration::from_millis(300);
    while Instant::now() < limit && started.elapsed() < CALL {
        if matches!(lock(host).status(), Status::Failed(_)) {
            return true;
        }
        std::thread::sleep(PAUSE);
    }
    false
}

/// Whether a reply is within its bounds.
fn checked<T>(reply: T, valid: impl FnOnce(&T) -> bool) -> Result<T, Error> {
    if valid(&reply) {
        Ok(reply)
    } else {
        Err(Error::Crashed)
    }
}

/// The plugins that the app knows, whether they can be asked or not.
pub(crate) struct Registry {
    bundled: Vec<Bundled>,
    /// From the Marketplace.
    third_party: Vec<Plugin>,
}

struct Bundled {
    id: String,
    name: &'static str,
    host: SharedHost,
    enabled: bool,
}

impl Default for Registry {
    fn default() -> Self {
        Self::of(native_plugins::targets())
    }
}

impl Registry {
    fn of(shipped: Vec<Shipped>) -> Self {
        let bundled = |plugin: Shipped| Bundled {
            id: plugin.id,
            name: plugin.name,
            host: Arc::new(Mutex::new(plugin.host)),
            enabled: true,
        };
        Self {
            bundled: shipped.into_iter().map(bundled).collect(),
            third_party: Vec::new(),
        }
    }

    /// The plugins with debuggers.
    pub(crate) fn debuggers() -> Self {
        Self::of(native_plugins::debuggers())
    }

    pub(crate) fn plugins(&self) -> Plugins {
        let bundled = self.bundled.iter().map(|plugin| Plugin {
            id: plugin.id.clone(),
            name: plugin.name.to_owned(),
            host: if plugin.enabled {
                Ok(Arc::clone(&plugin.host))
            } else {
                Err(Absence::Disabled)
            },
        });
        Plugins(bundled.chain(self.third_party.iter().cloned()).collect())
    }

    /// Turns the bundled plugins on, but not those with these IDs.
    pub(crate) fn configure(&mut self, disabled: &[String]) {
        for plugin in &mut self.bundled {
            let enabled = !disabled.contains(&plugin.id);
            if plugin.enabled != enabled {
                plugin.enabled = enabled;
                lock(&plugin.host).set_enabled(enabled);
            }
        }
    }

    /// The plugins of this distribution: the ID and the name of each one.
    pub(crate) fn bundled(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.bundled
            .iter()
            .map(|plugin| (plugin.id.as_str(), plugin.name))
    }

    /// What the worker of a bundled plugin does now.
    pub(crate) fn status(&self, id: &str) -> Option<Status> {
        let plugin = self.bundled.iter().find(|plugin| plugin.id == id)?;
        let host = lock(&plugin.host);
        host.inspect();
        Some(host.status())
    }

    /// Starts the worker of a bundled plugin again with the next call.
    pub(crate) fn restart(&self, id: &str) {
        if let Some(plugin) = self.bundled.iter().find(|plugin| plugin.id == id) {
            lock(&plugin.host).restart();
        }
    }

    /// The project is closed: its workers end, and start again when they are asked.
    pub(crate) fn close_project(&mut self) {
        for plugin in &self.bundled {
            lock(&plugin.host).close_project();
        }
        self.third_party.clear();
    }

    pub(crate) fn stop(&self) {
        for plugin in &self.bundled {
            lock(&plugin.host).stop();
        }
    }

    /// Takes over what the Marketplace installed. True when it changed.
    #[cfg(feature = "marketplace")]
    pub(crate) fn set_third_party(
        &mut self,
        plugins: impl Iterator<Item = (String, String, Result<SharedHost, Absence>)>,
    ) -> bool {
        let plugins: Vec<Plugin> = plugins
            .filter(|(id, ..)| !self.bundled.iter().any(|plugin| plugin.id == *id))
            .map(|(id, name, host)| Plugin { id, name, host })
            .collect();
        let changed = !Plugins(plugins.clone()).same(&Plugins(self.third_party.clone()));
        if changed {
            self.third_party = plugins;
        }
        changed
    }

    /// With one plugin.
    #[cfg(all(test, unix))]
    pub(crate) fn with(id: &str, host: Host) -> Self {
        Self {
            bundled: vec![Bundled {
                id: id.into(),
                name: "Example targets",
                host: Arc::new(Mutex::new(host)),
                enabled: true,
            }],
            third_party: Vec::new(),
        }
    }

    /// Without bundled plugins.
    #[cfg(all(test, feature = "marketplace"))]
    pub(crate) fn empty() -> Self {
        Self {
            bundled: Vec::new(),
            third_party: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn host(&self, id: &str) -> Option<&SharedHost> {
        let plugin = self.bundled.iter().find(|plugin| plugin.id == id)?;
        Some(&plugin.host)
    }
}

/// Asks the plugins, starts programs and reads the credential store.
pub(crate) struct Real {
    plugins: Plugins,
    secrets: Secrets,
    typed: Typed,
    root: PathBuf,
    cancel: Cancel,
}

impl Real {
    pub(super) fn new(launcher: &Launcher, cancel: Cancel) -> Self {
        Self {
            plugins: launcher.plugins.clone(),
            secrets: launcher.secrets.clone(),
            typed: launcher.typed.clone(),
            root: launcher.root.clone(),
            cancel,
        }
    }
}

impl EngineHost for Real {
    fn kinds(&self, plugin: &str) -> Result<Vec<Kind>, Error> {
        self.plugins.kinds(plugin, &self.cancel)
    }

    fn form(&self, plugin: &str, request: &FormRequest) -> Result<Form, Error> {
        let form = self.plugins.call(plugin, FORM, request, &self.cancel)?;
        checked(form, Form::is_valid)
    }

    fn check(&self, plugin: &str, request: &CheckRequest) -> Result<Check, Error> {
        let check = self.plugins.call(plugin, CHECK, request, &self.cancel)?;
        checked(check, Check::is_valid)
    }

    fn place(&self, plugin: &str, request: &PlaceRequest) -> Result<PlaceReply, Error> {
        let reply = self.plugins.call(plugin, PLACE, request, &self.cancel)?;
        checked(reply, PlaceReply::is_valid)
    }

    fn command(&self, plugin: &str, request: &CommandRequest) -> Result<CommandReply, Error> {
        let reply = self.plugins.call(plugin, COMMAND, request, &self.cancel)?;
        checked(reply, CommandReply::is_valid)
    }

    fn run(&self, commands: Vec<(Runnable, Duration)>) -> Vec<Outcome> {
        std::thread::scope(|scope| {
            let running: Vec<_> = commands
                .into_iter()
                .map(|(command, timeout)| {
                    scope.spawn(move || process::capture(command, timeout, &self.cancel))
                })
                .collect();
            let lost = |_| Outcome::Failed {
                message: String::new(),
            };
            running
                .into_iter()
                .map(|thread| thread.join().unwrap_or_else(lost))
                .collect()
        })
    }

    fn secret(&self, target: &Saved, field: &str) -> Result<String, String> {
        match self.typed.get(&(target.id.clone(), field.to_owned())) {
            Some(Some(typed)) => Ok(typed.expose().to_owned()),
            Some(None) => Err(t!("targets.secret.removed").into_owned()),
            None => self.secrets.read(&self.root, target, field),
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.is_set()
    }
}
