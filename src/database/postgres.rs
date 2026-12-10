//! PostgreSQL over the simple query protocol: values arrive as text, the way `psql`
//! prints them, so every column type shows without a conversion of its own.

use super::driver::{self, Canceller, Connection, Pager};
use super::{Source, Tls};
use futures_util::StreamExt;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

pub struct Postgres {
    runtime: Runtime,
    client: Client,
    tls: MakeRustlsConnect,
    version: Option<String>,
    /// The server sent a message the simple query protocol does not expect, such as
    /// the start of `COPY` data, and still waits for its end: run nothing more here.
    broken: bool,
}

/// Accepts any server certificate, as `psql` does with `sslmode` `prefer` and `require`:
/// the connection is encrypted, but the server is not authenticated.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_connector(tls: Tls) -> Result<MakeRustlsConnect, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("TLS: {error}"))?;
    let config = if tls == Tls::VerifyFull {
        builder.with_root_certificates(RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        })
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
    };
    Ok(MakeRustlsConnect::new(config.with_no_client_auth()))
}

/// The root certificate file `psql` would trust the server by, if one is set: libpq then
/// verifies the server with it, which this client does not do for a source saved before
/// the Encryption setting existed. `default` is where libpq looks without
/// `PGSSLROOTCERT`; when that place cannot be told, a certificate is assumed.
fn root_certificate(variable: Option<OsString>, default: Option<PathBuf>) -> Option<String> {
    if let Some(file) = variable.filter(|file| !file.is_empty()) {
        return Some(file.to_string_lossy().into_owned());
    }
    match default {
        Some(default) => default
            .is_file()
            .then(|| default.to_string_lossy().into_owned()),
        None => Some("root.crt in the PostgreSQL user directory".to_owned()),
    }
}

/// Where libpq looks for `root.crt`: `$HOME/.postgresql` on Unix, whose home directory
/// is the effective user's when `HOME` is empty, and `postgresql` in the roaming
/// application data folder on Windows. Neither is known without its variable or folder.
fn default_root_certificate(
    home: Option<PathBuf>,
    roaming: Option<PathBuf>,
    windows: bool,
) -> Option<PathBuf> {
    if windows {
        roaming.map(|roaming| roaming.join("postgresql").join("root.crt"))
    } else {
        home.map(|home| home.join(".postgresql").join("root.crt"))
    }
}

/// A directory from an environment variable, unless it is unset or empty.
fn directory(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// A source saved before the Encryption setting existed is not connected while a root
/// certificate would have decided how `psql` verifies the server. Saved choices win.
fn legacy_guard(source: &Source, root: Option<String>) -> Result<(), String> {
    match root {
        Some(file) if source.tls.is_none() && source.encryption() != Tls::Disable => {
            Err(t!("database.error.encryption_choice", file = file).into_owned())
        }
        _ => Ok(()),
    }
}

/// The server's message with its detail and hint, as `psql` prints them.
fn message(error: &tokio_postgres::Error) -> String {
    let Some(db) = error.as_db_error() else {
        return match std::error::Error::source(error) {
            Some(source) => format!("{error}: {source}"),
            None => error.to_string(),
        };
    };
    let mut text = format!("{}: {}", db.severity(), db.message());
    if let Some(detail) = db.detail() {
        text.push_str(&format!("\nDETAIL: {detail}"));
    }
    if let Some(hint) = db.hint() {
        text.push_str(&format!("\nHINT: {hint}"));
    }
    text
}

impl Postgres {
    pub fn connect(source: &Source, password: Option<&str>) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        let mut config = tokio_postgres::Config::new();
        let host = source.host.trim();
        config
            .host(if host.is_empty() { "localhost" } else { host })
            .port(driver::port(&source.port, 5432)?)
            .user(match source.user.trim() {
                "" => driver::system_user(),
                user => user.to_owned(),
            })
            .application_name("Neruvik")
            .connect_timeout(driver::CONNECT_TIMEOUT)
            .ssl_mode(match source.encryption() {
                Tls::Disable => SslMode::Disable,
                Tls::Prefer => SslMode::Prefer,
                Tls::Require | Tls::VerifyFull => SslMode::Require,
            });
        if !source.database.trim().is_empty() {
            config.dbname(source.database.trim());
        }
        if let Some(password) = password {
            config.password(password);
        }
        legacy_guard(
            source,
            root_certificate(
                std::env::var_os("PGSSLROOTCERT"),
                default_root_certificate(
                    directory("HOME"),
                    directories::BaseDirs::new().map(|dirs| dirs.config_dir().to_path_buf()),
                    cfg!(windows),
                ),
            ),
        )?;
        let tls = tls_connector(source.encryption())?;
        // `connect_timeout` covers only the TCP connection: bound TLS, authentication
        // and the first answer too, as the interface cannot cancel them.
        let timeout = || {
            t!(
                "database.error.setup_timeout",
                seconds = driver::SETUP_TIMEOUT.as_secs()
            )
            .into_owned()
        };
        let (client, connection) = runtime
            .block_on(async {
                tokio::time::timeout(driver::SETUP_TIMEOUT, config.connect(tls.clone())).await
            })
            .map_err(|_| timeout())?
            .map_err(|error| message(&error))?;
        // A current-thread runtime drives the connection only inside `block_on`, so
        // rows stay on the server's side until a page asks for them.
        runtime.spawn(connection);
        let shown = runtime
            .block_on(async {
                tokio::time::timeout(
                    driver::SETUP_TIMEOUT,
                    client.simple_query("SHOW server_version"),
                )
                .await
            })
            .map_err(|_| timeout())?;
        let version = shown.ok().and_then(|messages| {
            messages.into_iter().find_map(|message| match message {
                SimpleQueryMessage::Row(row) => row.try_get(0).ok()?.and_then(super::short_version),
                _ => None,
            })
        });
        Ok(Self {
            runtime,
            client,
            tls,
            version,
            broken: false,
        })
    }
}

/// How the end of an abandoned result is reported: only the cancel itself is expected,
/// and any other error reaches the user.
fn cleanup_outcome(
    code: Option<&SqlState>,
    message: impl FnOnce() -> String,
) -> Result<(), String> {
    match code {
        Some(&SqlState::QUERY_CANCELED) => Ok(()),
        _ => Err(message()),
    }
}

/// What ends an abandoned result: the error the server sent, with its state.
trait Ended {
    fn code(&self) -> Option<&SqlState>;
    fn text(&self) -> String;
}

impl Ended for tokio_postgres::Error {
    fn code(&self) -> Option<&SqlState> {
        tokio_postgres::Error::code(self)
    }

    fn text(&self) -> String {
        message(self)
    }
}

/// Reads an abandoned result until the server ends it.
async fn drain<T, E: Ended>(
    mut stream: std::pin::Pin<&mut impl futures_util::Stream<Item = Result<T, E>>>,
) -> Result<(), String> {
    while let Some(received) = stream.next().await {
        if let Err(error) = received {
            return cleanup_outcome(error.code(), || error.text());
        }
    }
    Ok(())
}

impl Postgres {
    /// Stops a result the pager no longer wants and retires the session. The server
    /// may end the statement for another reason, such as a statement timeout, before it
    /// handles the cancel, and `query_canceled` does not say whose cancel it was: a
    /// request still on its way could stop the next statement instead.
    fn abandon(
        &mut self,
        mut stream: std::pin::Pin<&mut tokio_postgres::SimpleQueryStream>,
    ) -> Result<(), String> {
        if let Err(error) = self.canceller()() {
            // Reading the rest would wait for the whole script: leave it unread.
            self.broken = true;
            return Err(t!("database.error.cancel_failed", error = error).into_owned());
        }
        self.broken = true;
        self.runtime.block_on(drain(stream))
    }
}

impl Connection for Postgres {
    fn version(&mut self) -> Option<String> {
        self.version.clone()
    }

    fn canceller(&self) -> Canceller {
        let token = self.client.cancel_token();
        let tls = self.tls.clone();
        Arc::new(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            // The cancel connection can stall like any other: bound it, so a stop never
            // holds the worker or the panel for good.
            runtime
                .block_on(async {
                    tokio::time::timeout(driver::SETUP_TIMEOUT, token.cancel_query(tls.clone()))
                        .await
                })
                .map_err(|_| {
                    t!(
                        "database.error.setup_timeout",
                        seconds = driver::SETUP_TIMEOUT.as_secs()
                    )
                    .into_owned()
                })?
                .map_err(|error| message(&error))
        })
    }

    fn stream(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String> {
        let stream = self
            .runtime
            .block_on(self.client.simple_query_raw(sql))
            .map_err(|error| message(&error))?;
        let mut stream = std::pin::pin!(stream);
        let mut shown = false;
        while let Some(received) = self.runtime.block_on(stream.next()) {
            let received = match received {
                Ok(received) => received,
                // The server reported an error and is ready for the next query.
                Err(error) if error.as_db_error().is_some() => return Err(message(&error)),
                Err(error) => {
                    // A message outside the simple query protocol, which is what
                    // `COPY ... FROM STDIN` and `TO STDOUT` start; the server keeps
                    // waiting for the copy to end, which this protocol cannot send.
                    self.broken = true;
                    return Err(if error.is_closed() {
                        message(&error)
                    } else {
                        t!("database.error.copy_unsupported", error = message(&error)).into_owned()
                    });
                }
            };
            match received {
                SimpleQueryMessage::RowDescription(columns) => {
                    let names = columns.iter().map(|c| c.name().to_owned()).collect();
                    shown = pager.begin(names);
                }
                SimpleQueryMessage::Row(row) if shown => {
                    // A value that is not UTF-8, after a script changed `client_encoding`,
                    // is an error to show, not a reason to stop the worker.
                    let values = match (0..row.len())
                        .map(|index| row.try_get(index).map(|value| value.map(str::to_owned)))
                        .collect::<Result<_, _>>()
                    {
                        Ok(values) => values,
                        Err(error) => {
                            // A cancel that was sent is not one the server has acted on:
                            // retire the session so it cannot stop the next statement.
                            let _ = self.canceller()();
                            self.broken = true;
                            return Err(message(&error));
                        }
                    };
                    if !pager.row(values) {
                        return self.abandon(stream.as_mut());
                    }
                }
                SimpleQueryMessage::CommandComplete(_) if shown => {
                    pager.end();
                    shown = false;
                }
                _ => {}
            }
        }
        pager.finish();
        Ok(())
    }

    fn alive(&mut self) -> bool {
        !self.broken && !self.client.is_closed()
    }

    fn retired(&self) -> bool {
        self.broken
    }
}

#[cfg(test)]
mod tests {
    use super::super::driver::{Next, Page, Row};
    use super::super::Kind;
    use super::*;

    /// A server from `NERUVIK_TEST_POSTGRES`, as `host:port:user:password:database`.
    fn server() -> Option<(Source, String)> {
        let spec = std::env::var("NERUVIK_TEST_POSTGRES").ok()?;
        let mut parts = spec.splitn(5, ':').map(str::to_owned);
        let (host, port, user, password) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let source = Source {
            name: "test".into(),
            kind: Kind::Postgres,
            host,
            port,
            user,
            database: parts.next()?,
            ..Source::default()
        };
        Some((source, password))
    }

    fn collect(postgres: &mut Postgres, sql: &str, want: usize) -> Result<Vec<Row>, String> {
        let mut rows = Vec::new();
        let mut sink = |page: Page<'_>| {
            rows.extend(page.rows);
            Next::More(want)
        };
        postgres.stream(sql, &mut Pager::new(want, &mut sink))?;
        Ok(rows)
    }

    #[test]
    fn connection_errors_are_reported() {
        let source = Source {
            kind: Kind::Postgres,
            host: "127.0.0.1".into(),
            port: "1".into(),
            tls: Some(Tls::Disable),
            ..Source::default()
        };
        assert!(Postgres::connect(&source, None).is_err());
    }

    /// PR #45 review: a root certificate `psql` would verify with is not ignored for a
    /// source saved before the Encryption setting existed.
    struct Fake(Option<SqlState>);

    impl Ended for Fake {
        fn code(&self) -> Option<&SqlState> {
            self.0.as_ref()
        }

        fn text(&self) -> String {
            "ERROR: injected".to_owned()
        }
    }

    /// PR #45 review: the end of an abandoned result, with an injected error.
    #[test]
    fn an_abandoned_result_returns_an_error_other_than_the_cancel() {
        let run = |items: Vec<Result<(), Fake>>| {
            let stream = futures_util::stream::iter(items);
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime")
                .block_on(drain(std::pin::pin!(stream)))
        };
        assert_eq!(run(vec![Ok(()), Ok(())]), Ok(()), "the result simply ended");
        assert_eq!(
            run(vec![Ok(()), Err(Fake(Some(SqlState::QUERY_CANCELED)))]),
            Ok(())
        );
        assert_eq!(
            run(vec![Ok(()), Err(Fake(Some(SqlState::DISK_FULL)))]),
            Err("ERROR: injected".to_owned())
        );
    }

    /// PR #45 review: a cleanup error other than the cancel must not be hidden.
    #[test]
    fn a_cleanup_error_other_than_the_cancel_is_returned() {
        let failed = || "ERROR: disk full".to_owned();
        assert_eq!(
            cleanup_outcome(Some(&SqlState::QUERY_CANCELED), failed),
            Ok(())
        );
        assert_eq!(
            cleanup_outcome(Some(&SqlState::DISK_FULL), failed),
            Err("ERROR: disk full".to_owned())
        );
        assert!(cleanup_outcome(None, failed).is_err());
    }

    #[test]
    fn a_configured_root_certificate_is_found() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let file = temp.path().join("root.crt");
        assert_eq!(root_certificate(None, Some(file.clone())), None);
        assert_eq!(
            root_certificate(Some("/ca.pem".into()), None).as_deref(),
            Some("/ca.pem")
        );
        assert_eq!(root_certificate(Some("".into()), Some(file.clone())), None);
        std::fs::write(&file, "").expect("file");
        assert_eq!(
            root_certificate(None, Some(file.clone())).as_deref(),
            file.to_str()
        );
    }

    /// PR #45 review: each platform looks in its own place, and `APPDATA`-like folders
    /// do not stand in for an unknown home directory on Unix.
    #[test]
    fn the_default_root_certificate_follows_the_platform() {
        let home = || Some(PathBuf::from("/home/a"));
        let roaming = || Some(PathBuf::from("/roaming"));
        assert_eq!(
            default_root_certificate(home(), roaming(), false),
            Some(PathBuf::from("/home/a/.postgresql/root.crt"))
        );
        assert_eq!(default_root_certificate(None, roaming(), false), None);
        assert_eq!(
            default_root_certificate(home(), roaming(), true),
            Some(PathBuf::from("/roaming/postgresql/root.crt"))
        );
        assert_eq!(default_root_certificate(home(), None, true), None);
    }

    /// PR #45 review: without a known place for it, a root certificate is assumed.
    #[test]
    fn an_unknown_default_is_assumed_to_hold_a_root_certificate() {
        assert!(root_certificate(None, None).is_some());
        let unix_without_home = default_root_certificate(None, Some("/roaming".into()), false);
        assert!(root_certificate(None, unix_without_home).is_some());
    }

    /// PR #45 review: the guard refuses a legacy source, and only a legacy one.
    #[test]
    fn a_root_certificate_refuses_only_sources_without_a_saved_choice() {
        let root = || Some("/ca.pem".to_owned());
        let legacy = Source::default();
        assert!(legacy_guard(&legacy, root()).is_err());
        assert!(legacy_guard(&legacy, None).is_ok());
        for tls in [Tls::Disable, Tls::Prefer, Tls::Require, Tls::VerifyFull] {
            let saved = Source {
                tls: Some(tls),
                ..Source::default()
            };
            assert!(legacy_guard(&saved, root()).is_ok(), "{tls:?}");
        }
    }

    #[test]
    fn runs_for_real_against_a_test_server() {
        let Some((source, password)) = server() else {
            eprintln!("NERUVIK_TEST_POSTGRES not set, skipping");
            return;
        };
        let mut postgres = Postgres::connect(&source, Some(&password)).expect("connect");
        assert!(postgres.version().is_some());
        let rows = collect(
            &mut postgres,
            "CREATE TEMP TABLE t(id int, name text, at date); INSERT INTO t VALUES (1, NULL, '2024-02-29'); SELECT * FROM t",
            10,
        )
        .expect("script");
        let text = |value: &str| Some(value.to_owned());
        assert_eq!(rows, [vec![text("1"), None, text("2024-02-29")]]);
        let mut pages = 0;
        let mut sink = |_: Page<'_>| {
            pages += 1;
            Next::Stop
        };
        postgres
            .stream(
                "SELECT generate_series(1, 10000000)",
                &mut Pager::new(100, &mut sink),
            )
            .expect("stopped");
        assert_eq!(pages, 1);
        assert!(
            postgres.retired(),
            "a stopped result retires the session: its cancel may still be on the way"
        );
        let mut postgres = Postgres::connect(&source, Some(&password)).expect("reconnect");
        assert_eq!(
            collect(&mut postgres, "SELECT 2", 1).expect("next query"),
            [vec![text("2")]]
        );
        let error = collect(&mut postgres, "SELECT * FROM missing", 1).expect_err("missing");
        assert!(error.contains("missing"), "{error}");
        assert!(postgres.alive(), "a server error keeps the session");
        // PR #45 review: text the client cannot decode is an error, not a panic.
        let error = collect(
            &mut postgres,
            "SET client_encoding = 'LATIN1'; SELECT 'café'",
            1,
        )
        .expect_err("not UTF-8");
        assert!(
            error.contains("UTF-8") || error.contains("utf-8"),
            "{error}"
        );
        // PR #45 review: COPY leaves the session waiting for data it cannot send.
        let mut postgres = Postgres::connect(&source, Some(&password)).expect("connect");
        let error = collect(&mut postgres, "COPY (SELECT 1) TO STDOUT", 1).expect_err("copy");
        assert!(error.contains("COPY"), "{error}");
        assert!(!postgres.alive() && postgres.retired());
    }

    /// With `NERUVIK_TEST_POSTGRES_SELF_SIGNED=1` the server presents a self-signed certificate.
    #[test]
    fn unverified_tls_encrypts_and_verified_tls_checks_the_certificate() {
        let (Some((source, password)), Ok(_)) =
            (server(), std::env::var("NERUVIK_TEST_POSTGRES_SELF_SIGNED"))
        else {
            eprintln!("NERUVIK_TEST_POSTGRES_SELF_SIGNED not set, skipping");
            return;
        };
        let require = Source {
            tls: Some(Tls::Require),
            ..source.clone()
        };
        let mut postgres = Postgres::connect(&require, Some(&password)).expect("connect");
        let ssl = collect(
            &mut postgres,
            "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
            1,
        )
        .expect("ssl state");
        assert_eq!(ssl, [vec![Some("t".to_owned())]]);
        let verify = Source {
            tls: Some(Tls::VerifyFull),
            ..source
        };
        let error = Postgres::connect(&verify, Some(&password))
            .err()
            .expect("refused");
        assert!(error.to_lowercase().contains("certificate"), "{error}");
    }
}
