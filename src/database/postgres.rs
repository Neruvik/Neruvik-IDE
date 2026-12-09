//! PostgreSQL over the simple query protocol: values arrive as text, the way `psql`
//! prints them, so every column type shows without a conversion of its own.

use super::driver::{self, Canceller, Connection, Pager};
use super::{Source, Tls};
use futures_util::StreamExt;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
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
        Self::connect_within(source, password, driver::SETUP_TIMEOUT)
    }

    /// Connects, giving TLS, authentication and the version probe `setup` each.
    fn connect_within(
        source: &Source,
        password: Option<&str>,
        setup: std::time::Duration,
    ) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        let encryption = source.encryption()?;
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
            .ssl_mode(match encryption {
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
        let tls = tls_connector(encryption)?;
        // `connect_timeout` covers only the TCP connection: bound TLS, authentication
        // and the first answer too, as the interface cannot cancel them.
        let timeout = || t!("database.error.setup_timeout", seconds = setup.as_secs()).into_owned();
        let (client, connection) = runtime
            .block_on(async { tokio::time::timeout(setup, config.connect(tls.clone())).await })
            .map_err(|_| timeout())?
            .map_err(|error| message(&error))?;
        // A current-thread runtime drives the connection only inside `block_on`, so
        // rows stay on the server's side until a page asks for them.
        runtime.spawn(connection);
        let shown = runtime
            .block_on(async {
                tokio::time::timeout(setup, client.simple_query("SHOW server_version")).await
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

impl Postgres {
    /// Stops a result the pager no longer wants. The session is kept only when the
    /// server confirms the cancel by ending the statement with `query_canceled`: a
    /// cancel it has not acted on yet could stop the next statement instead.
    fn abandon(
        &mut self,
        mut stream: std::pin::Pin<&mut tokio_postgres::SimpleQueryStream>,
    ) -> Result<(), String> {
        if let Err(error) = self.canceller()() {
            // Reading the rest would wait for the whole script: leave it unread.
            self.broken = true;
            return Err(t!("database.error.cancel_failed", error = error).into_owned());
        }
        let mut failure = None;
        while let Some(received) = self.runtime.block_on(stream.next()) {
            if let Err(error) = received {
                failure = Some(error);
                break;
            }
        }
        match failure {
            Some(error) if error.code() == Some(&SqlState::QUERY_CANCELED) => Ok(()),
            // The script ended without the cancel, which may still reach the next one.
            None => {
                self.broken = true;
                Ok(())
            }
            // A later statement failed before the cancel arrived: tell the user.
            Some(error) => {
                self.broken = true;
                Err(message(&error))
            }
        }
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
            runtime
                .block_on(token.cancel_query(tls.clone()))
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
                            let _ = self.canceller()();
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

    /// PR #45 review: a server that accepts the connection but never answers the TLS
    /// request is given up after the setup time, not waited for.
    #[test]
    fn a_silent_server_times_out_during_setup() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        let silent = std::thread::spawn(move || listener.accept().map(|(stream, _)| stream));
        let source = Source {
            kind: Kind::Postgres,
            host: "127.0.0.1".into(),
            port: port.to_string(),
            tls: Some(Tls::Require),
            ..Source::default()
        };
        let started = std::time::Instant::now();
        let error = Postgres::connect_within(&source, None, std::time::Duration::from_secs(1))
            .err()
            .expect("timed out");
        assert_eq!(error, t!("database.error.setup_timeout", seconds = 1));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        drop(silent.join());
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
            !postgres.retired(),
            "a cancel the server confirmed keeps the session"
        );
        // PR #45 review: a statement that fails while the stopped result is read to
        // its end is reported, and the session is not kept.
        let mut postgres = Postgres::connect(&source, Some(&password)).expect("connect");
        let mut stop = |_: Page<'_>| Next::Stop;
        let error = postgres
            .stream(
                "SELECT generate_series(1, 200); SELECT 1 / 0",
                &mut Pager::new(100, &mut stop),
            )
            .expect_err("the later error is reported");
        assert!(error.contains("division by zero"), "{error}");
        assert!(postgres.retired());
        let mut postgres = Postgres::connect(&source, Some(&password)).expect("connect");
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
