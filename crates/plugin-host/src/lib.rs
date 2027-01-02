//! Supervises trusted native plugin processes and scopes callers to one project session.
mod install;
pub mod lifecycle;
mod process;

use neruvik_plugin_api::elastic::HttpResponse;
use neruvik_plugin_api::ui::{self, Event, Mount, Patch, Unmount, View};
use neruvik_plugin_api::{
    BUSY, Cancel, EXECUTE, EXECUTION, Execute, Identity, MAX_IN_FLIGHT, OUTCOME_UNKNOWN,
    Permission, ReplyPayload, write_call,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

const STARTUP: Duration = Duration::from_secs(5);
const EXECUTION_DEADLINE: Duration = Duration::from_secs(40);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    StaleView,
    Disabled,
    Stopped,
    Stopping,
    Missing,
    Installation,
    Manifest(ManifestError),
    Incompatible,
    Startup,
    Failed,
    Busy,
    Oversized,
    Timeout,
    OutcomeUnknown,
    Backend(String),
}

/// Failures in the declared permissions or dependency graph of a native package.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManifestError {
    Invalid,
    PermissionNotAllowed,
    MissingDependency,
    DependencyVersion,
    DependencyCycle,
}

impl From<ManifestError> for Error {
    fn from(error: ManifestError) -> Self {
        Self::Manifest(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Disabled,
    Stopped,
    Idle { version: Option<String> },
    Starting,
    Running { version: String, pid: u32 },
    Stopping,
    Failed(Error),
}

/// An installation slot defined by the distribution or verified package metadata.
#[derive(Clone, Debug)]
pub struct BundledPlugin {
    basename: &'static str,
    identity: Identity,
    environment: &'static [&'static str],
    permissions: &'static [Permission],
}

impl BundledPlugin {
    /// Registers the expected identity and the common basename of its manifest and launcher.
    ///
    /// The caller must take both values from trusted application code or verified package
    /// metadata. Do not construct registrations from project settings or worker responses.
    pub fn new(basename: &'static str, identity: Identity) -> Self {
        Self {
            basename,
            identity,
            environment: &[],
            permissions: &[],
        }
    }

    /// Allows named user settings from the IDE environment into this registered worker.
    #[must_use]
    pub fn with_environment(mut self, names: &'static [&'static str]) -> Self {
        self.environment = names;
        self
    }

    /// Allows the worker to declare access already authorized by this trusted registration.
    #[must_use]
    pub fn with_permissions(mut self, permissions: &'static [Permission]) -> Self {
        self.permissions = permissions;
        self
    }

    /// The access that the trusted registration allows the worker to declare.
    pub fn permissions(&self) -> &'static [Permission] {
        self.permissions
    }

    /// Returns the ID in the trusted registration.
    pub fn id(&self) -> &str {
        &self.identity.id
    }

    /// Validates a standalone installation in the given trusted directory without starting it.
    ///
    /// # Errors
    /// Returns installation, identity or manifest errors. Required peers are unavailable
    /// in a standalone slot.
    pub fn validate_installation(&self, root: &Path) -> Result<(), Error> {
        install::Installation::load(root, self, &[]).map(|_| ())
    }

    /// The distribution's Elasticsearch worker registration.
    pub fn elastic() -> Self {
        Self::new("neruvik-elastic", Identity::elastic())
            .with_permissions(&[Permission::Network, Permission::ConnectionCredentials])
    }
}

/// Supervises one registered plugin independently of other plugin hosts.
pub struct Host(Arc<Mutex<Control>>);

/// Whether a request can change external state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    ReadOnly,
    MayWrite,
}

/// Policy selected by the IDE for a plugin request.
#[derive(Clone, Copy, Debug)]
pub struct RequestOptions<'a> {
    pub locale: &'a str,
    /// The wait after the handshake, including time queued for delivery.
    pub timeout: Duration,
    pub effect: Effect,
}

#[derive(Clone)]
pub struct Client {
    control: Arc<Mutex<Control>>,
    generation: u64,
}

struct Control {
    plugin: BundledPlugin,
    root: Option<PathBuf>,
    dependencies: Arc<[BundledPlugin]>,
    enabled: bool,
    paused: bool,
    generation: u64,
    session: Option<(u64, Arc<Session>)>,
    installation: InstallationStatus,
}

#[derive(Default)]
enum InstallationStatus {
    #[default]
    Unchecked,
    Checking,
    Checked(Result<String, Error>),
}

impl Host {
    pub fn new(enabled: bool) -> Self {
        Self::bundled(BundledPlugin::elastic(), enabled)
    }

    /// Uses the trusted installation directory of the current IDE executable.
    pub fn bundled(plugin: BundledPlugin, enabled: bool) -> Self {
        Self::bundled_with_dependencies(plugin, enabled, Vec::new())
    }

    /// Registers the trusted installation slots visible to this worker's dependency declarations.
    pub fn bundled_with_dependencies(
        plugin: BundledPlugin,
        enabled: bool,
        dependencies: Vec<BundledPlugin>,
    ) -> Self {
        Self::with_root(
            plugin,
            std::env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(PathBuf::from)),
            enabled,
            dependencies,
        )
    }

    /// The caller must supply a trusted installation directory, independent of any project.
    pub fn installed_at(root: PathBuf) -> Self {
        Self::installed_bundled_at(BundledPlugin::elastic(), root)
    }

    /// A disabled slot that cannot resolve an executable from the IDE installation.
    pub fn uninstalled(plugin: BundledPlugin) -> Self {
        Self::with_root(plugin, None, false, Vec::new())
    }

    /// Uses an explicit trusted installation directory, independent of any project.
    pub fn installed_bundled_at(plugin: BundledPlugin, root: PathBuf) -> Self {
        Self::with_root(plugin, Some(root), true, Vec::new())
    }

    fn with_root(
        plugin: BundledPlugin,
        root: Option<PathBuf>,
        enabled: bool,
        dependencies: Vec<BundledPlugin>,
    ) -> Self {
        Self(Arc::new(Mutex::new(Control {
            plugin,
            root,
            dependencies: dependencies.into(),
            enabled,
            paused: false,
            generation: 0,
            session: None,
            installation: InstallationStatus::Unchecked,
        })))
    }

    pub fn client(&self) -> Client {
        Client {
            control: Arc::clone(&self.0),
            generation: self.0.lock().map_or(0, |control| control.generation),
        }
    }

    pub fn status(&self) -> Status {
        let Ok(control) = self.0.lock() else {
            return Status::Failed(Error::Failed);
        };
        if !control.enabled {
            return Status::Disabled;
        }
        let idle = || match &control.installation {
            InstallationStatus::Checked(Ok(version)) => Status::Idle {
                version: Some(version.clone()),
            },
            InstallationStatus::Checked(Err(error)) => Status::Failed(error.clone()),
            _ => Status::Idle { version: None },
        };
        let status = control
            .session
            .as_ref()
            .map_or_else(idle, |(epoch, session)| {
                session
                    .runtime
                    .lock()
                    .map_or(Status::Failed(Error::Failed), |runtime| {
                        if *epoch != control.generation && runtime.reaped {
                            idle()
                        } else {
                            runtime.status.clone()
                        }
                    })
            });
        if control.paused && status != Status::Stopping {
            Status::Stopped
        } else {
            status
        }
    }

    /// Discover installation metadata asynchronously without launching the worker.
    pub fn inspect(&self) {
        let Ok(mut control) = self.0.lock() else {
            return;
        };
        if !control.enabled || !matches!(control.installation, InstallationStatus::Unchecked) {
            return;
        }
        let epoch = control.generation;
        let root = control.root.clone();
        let plugin = control.plugin.clone();
        let dependencies = Arc::clone(&control.dependencies);
        let shared = Arc::clone(&self.0);
        control.installation = InstallationStatus::Checking;
        if std::thread::Builder::new()
            .name("plugin-installation".into())
            .spawn(move || {
                let result = root
                    .ok_or(Error::Missing)
                    .and_then(|root| install::Installation::load(&root, &plugin, &dependencies))
                    .map(|install| install.manifest.version);
                if let Ok(mut control) = shared.lock()
                    && control.generation == epoch
                {
                    control.installation = InstallationStatus::Checked(result);
                }
            })
            .is_err()
        {
            control.installation = InstallationStatus::Checked(Err(Error::Startup));
        }
    }

    pub fn pending_write(&self) -> bool {
        self.0.lock().is_ok_and(|control| {
            control.session.as_ref().is_some_and(|(_, session)| {
                session.runtime.lock().is_ok_and(|runtime| {
                    runtime
                        .pending
                        .values()
                        .any(|pending| pending.write && pending.submitted)
                })
            })
        })
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.reset(|control| {
            control.enabled = enabled;
            if enabled {
                control.paused = false;
            }
        });
    }

    pub fn stop(&mut self) {
        self.reset(|control| control.paused = true);
    }

    pub fn restart(&mut self) {
        self.reset(|control| control.paused = false);
    }

    pub fn close_project(&mut self) {
        self.reset(|_| {});
    }

    fn reset(&mut self, change: impl FnOnce(&mut Control)) {
        if let Ok(mut control) = self.0.lock() {
            change(&mut control);
            control.generation = control.generation.wrapping_add(1);
            control.installation = InstallationStatus::Unchecked;
            if let Some((_, session)) = &control.session {
                session.stop();
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
        let session = self.0.lock().ok().and_then(|control| {
            control
                .session
                .as_ref()
                .map(|(_, session)| Arc::clone(session))
        });
        if let Some(session) = session
            && let Ok(runtime) = session.runtime.lock()
        {
            // The event loop is already closed when the IDE drops its host.
            let _result = session
                .changed
                .wait_timeout_while(runtime, STARTUP, |state| !state.reaped);
        }
    }
}

impl Client {
    /// Identifies this client within the lifetime of its host.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Starts validation and the handshake on the supervisor thread without dispatching a request.
    /// Observe the result through [`Host::status`].
    ///
    /// # Errors
    /// Returns an error if the session cannot be scheduled for this client.
    pub fn start(&self, locale: &str) -> Result<(), Error> {
        self.session(locale).map(|_| ())
    }

    /// Requests the plugin's current definition of a view.
    ///
    /// # Errors
    /// Returns lifecycle, transport or view validation failures.
    pub fn mount_view(&self, mount: &Mount) -> Result<View, Error> {
        let view: View = self.call(ui::MOUNT, mount, &mount.locale, false, STARTUP)?;
        if view.id != mount.view || !view.is_valid() || !self.fits_panel(&view) {
            return Err(Error::Incompatible);
        }
        Ok(view)
    }

    /// Whether the plugin declared what the view uses.
    fn fits_panel(&self, view: &View) -> bool {
        self.control
            .lock()
            .is_ok_and(|control| view.fits_panel(&control.plugin.identity.capabilities))
    }

    /// Dispatches a UI action in the process generation that mounted the view.
    ///
    /// # Errors
    /// Returns lifecycle, transport or patch validation failures.
    pub fn view_event(&self, event: &Event, locale: &str) -> Result<Patch, Error> {
        let patch: Patch = self.call(ui::EVENT, event, locale, false, STARTUP)?;
        if patch.view != event.view {
            return Err(Error::Incompatible);
        }
        if patch.base_revision != event.revision {
            return Err(Error::StaleView);
        }
        if patch.replacement.as_ref().is_some_and(|view| {
            view.id != event.view
                || view.revision <= event.revision
                || !view.is_valid()
                || !self.fits_panel(view)
        }) {
            return Err(Error::Incompatible);
        }
        Ok(patch)
    }

    /// Notifies an existing process that a panel was closed.
    ///
    /// # Errors
    /// Returns lifecycle or transport failures. This never launches a process.
    pub fn unmount_view(&self, unmount: &Unmount) -> Result<(), Error> {
        let session = {
            let control = self.control.lock().map_err(|_| Error::Failed)?;
            let Some((generation, session)) = &control.session else {
                return Err(Error::Stopped);
            };
            if *generation != self.generation || control.generation != self.generation {
                return Err(Error::Stopped);
            }
            Arc::clone(session)
        };
        request(&session, ui::UNMOUNT, unmount, false, STARTUP)
    }

    fn session(&self, locale: &str) -> Result<Arc<Session>, Error> {
        let mut control = self.control.lock().map_err(|_| Error::Failed)?;
        if !control.enabled {
            return Err(Error::Disabled);
        }
        if control.paused || self.generation != control.generation {
            return Err(Error::Stopped);
        }
        if let Some((generation, session)) = &control.session {
            if *generation == self.generation {
                return Ok(Arc::clone(session));
            }
            if !session.runtime.lock().map_err(|_| Error::Failed)?.reaped {
                return Err(Error::Stopping);
            }
        }
        let root = control.root.clone().ok_or(Error::Missing)?;
        let session = Session::start(
            root,
            control.plugin.clone(),
            Arc::clone(&control.dependencies),
            locale.to_owned(),
        )?;
        control.session = Some((self.generation, Arc::clone(&session)));
        Ok(session)
    }

    /// # Errors
    /// Returns installation, lifecycle or backend failures without replaying the operation.
    pub fn execute(&self, request: &Execute<'_>, locale: &str) -> Result<HttpResponse, Error> {
        self.execute_with_timeout(request, locale, EXECUTION_DEADLINE)
    }

    fn execute_with_timeout(
        &self,
        request: &Execute<'_>,
        locale: &str,
        timeout: Duration,
    ) -> Result<HttpResponse, Error> {
        let write = !matches!(request.method.as_str(), "GET" | "HEAD");
        self.call(EXECUTE, request, locale, write, timeout)
    }

    /// Calls a method on this registered plugin. The caller must authorize the
    /// operation and classify it before dispatch. The host never replays requests.
    ///
    /// # Errors
    /// Returns lifecycle, transport, or backend errors. Interrupted writes can
    /// return an unknown outcome.
    pub fn invoke<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
        options: RequestOptions<'_>,
    ) -> Result<T, Error> {
        self.call(
            method,
            params,
            options.locale,
            options.effect == Effect::MayWrite,
            options.timeout,
        )
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
        locale: &str,
        write: bool,
        timeout: Duration,
    ) -> Result<T, Error> {
        let session = self.session(locale)?;
        request(&session, method, params, write, timeout)
    }
}

fn request<T: DeserializeOwned>(
    session: &Session,
    method: &str,
    params: &impl Serialize,
    write: bool,
    timeout: Duration,
) -> Result<T, Error> {
    let (id, reply) = session.reserve(write)?;
    let mut bytes = Vec::new();
    if write_call(&mut bytes, Some(id), method, Some(params)).is_err() {
        session.abandon(id);
        return Err(Error::Oversized);
    }
    session.send(id, bytes)?;
    match reply.recv_timeout(timeout) {
        Ok(result) => serde_json::from_value(result?).map_err(|_| uncertain(write, Error::Failed)),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(uncertain(write, Error::Failed)),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            if session.abandon(id) {
                let mut notification = Vec::new();
                if write_call(
                    &mut notification,
                    None,
                    "$/cancelRequest",
                    Some(&Cancel { id }),
                )
                .is_ok()
                {
                    let _ = session.outbox.try_send(Outgoing::Control(notification));
                }
            }
            Err(uncertain(write, Error::Timeout))
        }
    }
}

struct Pending {
    tx: mpsc::Sender<Result<Value, Error>>,
    write: bool,
    submitted: bool,
}

struct Runtime {
    status: Status,
    reaped: bool,
    stop: bool,
    next_id: u64,
    pending: BTreeMap<u64, Pending>,
}

enum Outgoing {
    Request(u64, Vec<u8>),
    Control(Vec<u8>),
}

struct Session {
    runtime: Mutex<Runtime>,
    changed: Condvar,
    outbox: mpsc::SyncSender<Outgoing>,
}

type Response = mpsc::Receiver<Result<Value, Error>>;

impl Session {
    fn start(
        root: PathBuf,
        plugin: BundledPlugin,
        dependencies: Arc<[BundledPlugin]>,
        locale: String,
    ) -> Result<Arc<Self>, Error> {
        let (outbox, outgoing) = mpsc::sync_channel(MAX_IN_FLIGHT + 4);
        let session = Arc::new(Self {
            runtime: Mutex::new(Runtime {
                status: Status::Starting,
                reaped: false,
                stop: false,
                next_id: 3,
                pending: BTreeMap::new(),
            }),
            changed: Condvar::new(),
            outbox,
        });
        let owner = Arc::clone(&session);
        std::thread::Builder::new()
            .name("plugin-supervisor".into())
            .spawn(move || {
                let error = match install::Installation::load(&root, &plugin, &dependencies) {
                    Ok(installation) => {
                        process::run(&owner, installation, &plugin, locale, outgoing)
                    }
                    Err(error) => error,
                };
                owner.finished(error);
            })
            .map_err(|_| Error::Startup)?;
        Ok(session)
    }

    fn reserve(&self, write: bool) -> Result<(u64, Response), Error> {
        let runtime = self.runtime.lock().map_err(|_| Error::Failed)?;
        let (mut runtime, _) = self
            .changed
            .wait_timeout_while(runtime, STARTUP, |state| state.status == Status::Starting)
            .map_err(|_| Error::Failed)?;
        match &runtime.status {
            Status::Running { .. } => {}
            Status::Starting => return Err(Error::Startup),
            Status::Failed(error) => return Err(error.clone()),
            _ => return Err(Error::Stopped),
        }
        if runtime.pending.len() >= MAX_IN_FLIGHT {
            return Err(Error::Busy);
        }
        let id = runtime.next_id;
        runtime.next_id = id.checked_add(1).ok_or(Error::Failed)?;
        let (tx, rx) = mpsc::channel();
        runtime.pending.insert(
            id,
            Pending {
                tx,
                write,
                submitted: false,
            },
        );
        Ok((id, rx))
    }

    fn send(&self, id: u64, bytes: Vec<u8>) -> Result<(), Error> {
        let mut runtime = self.runtime.lock().map_err(|_| Error::Failed)?;
        // The session ended since the request was reserved. The reply already says why.
        let Some(pending) = runtime.pending.get_mut(&id) else {
            return Ok(());
        };
        match self.outbox.try_send(Outgoing::Request(id, bytes)) {
            Ok(()) => {
                pending.submitted = true;
                Ok(())
            }
            Err(error) => {
                runtime.pending.remove(&id);
                Err(match error {
                    mpsc::TrySendError::Full(_) => Error::Busy,
                    mpsc::TrySendError::Disconnected(_) => Error::Failed,
                })
            }
        }
    }

    fn abandon(&self, id: u64) -> bool {
        self.runtime
            .lock()
            .is_ok_and(|mut runtime| runtime.pending.remove(&id).is_some())
    }

    fn reply(&self, id: u64, payload: ReplyPayload) {
        let pending = self
            .runtime
            .lock()
            .ok()
            .and_then(|mut runtime| runtime.pending.remove(&id));
        if let Some(pending) = pending {
            let result = match payload {
                ReplyPayload::Result(result) => Ok(result),
                ReplyPayload::Error(error) => match error.code {
                    EXECUTION => Err(Error::Backend(error.message)),
                    ui::STALE_VIEW if !pending.write => Err(Error::StaleView),
                    BUSY => Err(Error::Busy),
                    OUTCOME_UNKNOWN => Err(Error::OutcomeUnknown),
                    _ => Err(uncertain(pending.write, Error::Failed)),
                },
            };
            let _ = pending.tx.send(result);
        }
    }

    fn stop(&self) {
        if let Ok(mut runtime) = self.runtime.lock()
            && !runtime.reaped
        {
            runtime.stop = true;
            runtime.status = Status::Stopping;
            settle(&mut runtime, &Error::Stopped);
            self.changed.notify_all();
        }
    }

    fn stopped(&self) -> bool {
        self.runtime.lock().map_or(true, |runtime| runtime.stop)
    }

    fn finished(&self, error: Error) {
        if let Ok(mut runtime) = self.runtime.lock() {
            settle(&mut runtime, &error);
            runtime.status = if runtime.stop {
                Status::Stopped
            } else {
                Status::Failed(error)
            };
            runtime.reaped = true;
            self.changed.notify_all();
        }
    }
}

fn uncertain(write: bool, error: Error) -> Error {
    if write { Error::OutcomeUnknown } else { error }
}

fn settle(runtime: &mut Runtime, error: &Error) {
    for (_, pending) in std::mem::take(&mut runtime.pending) {
        let _ = pending.tx.send(Err(uncertain(
            pending.write && pending.submitted,
            error.clone(),
        )));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
