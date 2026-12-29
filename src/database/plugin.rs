//! Adapts the database pager to an installed native engine.
use super::{Kind, Source, driver};
use neruvik_database::protocol::{self, Connect, Connected, Cursor, More, Query, Reply};
use neruvik_plugin_api::Permission;
use neruvik_plugin_host::{BundledPlugin, Client, Effect, Error, Host, RequestOptions};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SESSION: AtomicU64 = AtomicU64::new(1);

pub(super) struct Hosts([Host; 3]);

impl Default for Hosts {
    fn default() -> Self {
        Self(Kind::ENGINES.map(bundled))
    }
}

impl Hosts {
    pub(super) fn host(&self, kind: Kind) -> &Host {
        &self.0[index(kind)]
    }

    pub(super) fn host_mut(&mut self, kind: Kind) -> &mut Host {
        &mut self.0[index(kind)]
    }

    #[cfg(feature = "marketplace")]
    pub(super) fn replace(&mut self, kind: Kind, host: Host) -> Host {
        std::mem::replace(&mut self.0[index(kind)], host)
    }
}

fn index(kind: Kind) -> usize {
    match kind {
        Kind::Sqlite => 0,
        Kind::Postgres => 1,
        Kind::Mysql => 2,
    }
}

pub(crate) fn registration(kind: Kind) -> BundledPlugin {
    let plugin = BundledPlugin::new(kind.executable(), kind.identity());
    match kind {
        Kind::Sqlite => {
            plugin.with_permissions(&[Permission::WorkspaceRead, Permission::WorkspaceWrite])
        }
        Kind::Postgres => plugin
            .with_permissions(&[Permission::Network, Permission::ConnectionCredentials])
            .with_environment(&[
                "USER",
                "USERNAME",
                "HOME",
                "APPDATA",
                "PGSSLMODE",
                "PGSSLROOTCERT",
            ]),
        Kind::Mysql => plugin
            .with_permissions(&[Permission::Network, Permission::ConnectionCredentials])
            .with_environment(&["USER", "USERNAME", "HOME"]),
    }
}

pub(crate) fn bundled(kind: Kind) -> Host {
    #[cfg(test)]
    if let Some(directory) = std::env::var_os("NERUVIK_QA_DATABASE_PLUGIN_DIR") {
        return Host::installed_bundled_at(registration(kind), directory.into());
    }
    crate::native_plugins::bundled(registration(kind), enabled(kind))
}

pub(crate) fn enabled(kind: Kind) -> bool {
    match kind {
        Kind::Sqlite => cfg!(feature = "sqlite"),
        Kind::Postgres => cfg!(feature = "postgres"),
        Kind::Mysql => cfg!(feature = "mysql"),
    }
}

struct Remote {
    client: Client,
    session: u64,
    operation: Arc<AtomicU64>,
    version: Option<String>,
    reusable_after_cancel: bool,
    alive: bool,
    usage: SessionUse,
}

#[derive(Clone, Copy)]
pub(super) enum SessionUse {
    Queries,
    Catalog,
}

pub(super) fn open(
    client: &Client,
    root: &Path,
    source: &Source,
    enabled: bool,
    password: impl FnOnce() -> Option<String>,
) -> Result<Box<dyn driver::Connection>, String> {
    open_session(client, root, source, enabled, password, SessionUse::Queries)
}

pub(super) fn open_session(
    client: &Client,
    root: &Path,
    source: &Source,
    enabled: bool,
    password: impl FnOnce() -> Option<String>,
    usage: SessionUse,
) -> Result<Box<dyn driver::Connection>, String> {
    if !enabled {
        return Err(t!(
            "database.error.driver_disabled",
            driver = source.kind.title()
        )
        .into_owned());
    }
    let session = SESSION.fetch_add(1, Ordering::Relaxed);
    let source = source.clone();
    let request = Connect {
        session,
        root: PathBuf::from(root),
        password: (source.kind != Kind::Sqlite).then(password).flatten(),
        source,
    };
    let connection: Connected = call(
        client,
        protocol::CONNECT,
        &request,
        Effect::ReadOnly,
        driver::SETUP_TIMEOUT + Duration::from_secs(5),
    )
    .map_err(plugin_error)?;
    Ok(Box::new(Remote {
        client: client.clone(),
        session,
        operation: Arc::default(),
        version: connection.version,
        reusable_after_cancel: connection.reusable_after_cancel,
        alive: true,
        usage,
    }))
}

impl Remote {
    fn next(&mut self, method: &str, request: &impl Serialize) -> Result<Reply, String> {
        let (effect, timeout) = match self.usage {
            SessionUse::Queries => (Effect::MayWrite, Duration::from_hours(24)),
            SessionUse::Catalog => (Effect::ReadOnly, driver::SETUP_TIMEOUT),
        };
        call(&self.client, method, request, effect, timeout).map_err(|error| {
            self.alive = false;
            plugin_error(error)
        })
    }
}

impl driver::Connection for Remote {
    fn version(&mut self) -> Option<String> {
        self.version.clone()
    }

    fn canceller(&self) -> driver::Canceller {
        let session = self.session;
        let client = self.client.clone();
        let operation = Arc::clone(&self.operation);
        Arc::new(move || {
            let cursor = Cursor {
                session,
                operation: operation.load(Ordering::Acquire),
            };
            call(
                &client,
                protocol::CANCEL,
                &cursor,
                Effect::ReadOnly,
                driver::SETUP_TIMEOUT,
            )
            .map_err(plugin_error)
        })
    }

    fn begin(&mut self) {
        self.operation.fetch_add(1, Ordering::Release);
    }

    fn stream(&mut self, sql: &str, pager: &mut driver::Pager<'_>) -> Result<(), String> {
        let cursor = Cursor {
            session: self.session,
            operation: self.operation.load(Ordering::Acquire),
        };
        let mut reply = self.next(
            protocol::QUERY,
            &Query {
                cursor,
                sql: sql.to_owned(),
                rows: pager.requested(),
            },
        )?;
        loop {
            reply = match reply {
                Reply::Page {
                    columns,
                    rows,
                    last,
                } => {
                    let step = pager.deliver(driver::Page {
                        columns: &columns,
                        rows,
                        last,
                    });
                    if last {
                        return Ok(());
                    }
                    match step {
                        driver::Next::More(rows) => {
                            self.next(protocol::MORE, &More { cursor, rows })?
                        }
                        driver::Next::Stop => self.next(protocol::STOP, &cursor)?,
                    }
                }
                Reply::End { usable } => {
                    self.alive = usable;
                    return Ok(());
                }
                Reply::Failed { message, usable } => {
                    self.alive = usable;
                    return Err(message);
                }
            };
        }
    }

    fn alive(&mut self) -> bool {
        self.alive
    }

    fn retired(&self) -> bool {
        !self.alive
    }

    fn reusable_after_cancel(&self) -> bool {
        self.reusable_after_cancel
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let _: Result<(), _> = call(
            &self.client,
            protocol::CLOSE,
            &self.session,
            Effect::ReadOnly,
            Duration::from_secs(5),
        );
    }
}

fn call<T: DeserializeOwned>(
    client: &Client,
    method: &str,
    params: &impl Serialize,
    effect: Effect,
    timeout: Duration,
) -> Result<T, Error> {
    client.invoke(
        method,
        params,
        RequestOptions {
            locale: &rust_i18n::locale(),
            effect,
            timeout,
        },
    )
}

pub(super) fn plugin_error(error: Error) -> String {
    match error {
        Error::Backend(message) => message,
        Error::OutcomeUnknown => t!("database.error.plugin_unknown").into_owned(),
        Error::Missing | Error::Incompatible | Error::Installation => {
            t!("database.error.plugin_missing").into_owned()
        }
        Error::Manifest(error) => crate::native_plugins::manifest_error(error),
        Error::Oversized => t!("database.error.plugin_oversized").into_owned(),
        _ => t!("database.error.plugin_io").into_owned(),
    }
}
