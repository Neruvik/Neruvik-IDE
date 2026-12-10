//! MySQL and MariaDB over the text protocol: values arrive as the server prints them.

use super::driver::{self, Canceller, Connection, Pager, Row};
use super::{Source, Tls};
use mysql::prelude::Queryable;
use mysql::{Conn, DriverError, Error, LocalInfileHandler, Opts, OptsBuilder, SslOpts, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

pub struct Mysql {
    connection: Conn,
    opts: Opts,
    /// The server asked for a local file (`LOAD DATA LOCAL INFILE`), which is refused.
    refused: Arc<AtomicBool>,
    /// A stopped result could not be cancelled and was abandoned unread: the
    /// session is mid-response and must not run another statement.
    broken: bool,
}

fn message(error: &Error) -> String {
    match error {
        Error::MySqlError(server) => format!(
            "ERROR {} ({}): {}",
            server.code, server.state, server.message
        ),
        other => other.to_string(),
    }
}

fn text(value: Value) -> Option<String> {
    match value {
        Value::NULL => None,
        Value::Bytes(bytes) => Some(String::from_utf8(bytes).unwrap_or_else(|error| {
            // Bytes that are not text, such as a BLOB, in hex: distinct values stay distinct.
            let mut hex = String::from("0x");
            for byte in error.as_bytes() {
                hex.push_str(&format!("{byte:02x}"));
            }
            hex
        })),
        other => Some(other.as_sql(true)),
    }
}

/// Opens a connection, giving up when the server accepts TCP but never finishes the
/// handshake: the driver has no deadline for that, and the interface cannot cancel it.
/// An abandoned attempt ends on its own thread when the server answers or hangs up.
/// Queries keep having no time limit.
fn open(opts: Opts) -> Result<Result<Conn, Error>, String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(Conn::new(opts));
    });
    receiver.recv_timeout(driver::SETUP_TIMEOUT).map_err(|_| {
        t!(
            "database.error.setup_timeout",
            seconds = driver::SETUP_TIMEOUT.as_secs()
        )
        .into_owned()
    })
}

/// Whether an option file, or one it includes with `!include` or `!includedir`, sets
/// how the server is verified.
fn file_sets_ssl(file: &Path, depth: u8) -> bool {
    // `.mylogin.cnf` is encrypted: its presence is all that can be told.
    if file.ends_with(".mylogin.cnf") {
        return file.is_file();
    }
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    text.lines().any(|line| {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if let Some(path) = line.strip_prefix("!includedir") {
            return depth > 0 && directory_sets_ssl(Path::new(path.trim()), depth - 1);
        }
        if let Some(path) = line.strip_prefix("!include") {
            return depth > 0 && file_sets_ssl(Path::new(path.trim()), depth - 1);
        }
        !lower.starts_with(['#', ';']) && lower.starts_with("ssl")
    })
}

fn directory_sets_ssl(directory: &Path, depth: u8) -> bool {
    std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "cnf"))
        .any(|path| file_sets_ssl(&path, depth))
}

/// The option file of a `mysql` client that sets how the server is verified, if any:
/// the old client read it, this one does not.
fn option_file_with_ssl(home: Option<&Path>) -> Option<String> {
    let mut files = vec!["/etc/my.cnf".into(), "/etc/mysql/my.cnf".into()];
    if let Some(home) = home {
        files.push(home.join(".my.cnf"));
        files.push(home.join(".mylogin.cnf"));
    }
    files
        .into_iter()
        .find(|file| file_sets_ssl(file, 5))
        .map(|file| file.display().to_string())
}

impl Mysql {
    pub fn connect(source: &Source, password: Option<&str>) -> Result<Self, String> {
        let host = source.host.trim();
        let user = match source.user.trim() {
            "" => driver::system_user(),
            user => user.to_owned(),
        };
        let database = source.database.trim();
        let tls = source.encryption();
        if source.tls.is_none() && tls != Tls::Disable {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            if let Some(file) = option_file_with_ssl(home.as_deref()) {
                return Err(t!("database.error.encryption_choice", file = file).into_owned());
            }
        }
        let refused = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&refused);
        let builder = OptsBuilder::new()
            // The driver does not read local files: refuse the request, and retire the
            // connection, as the transfer is left unfinished.
            .local_infile_handler(Some(LocalInfileHandler::new(move |_, _| {
                flag.store(true, Ordering::Relaxed);
                Err(std::io::Error::other(
                    "LOAD DATA LOCAL INFILE is not supported",
                ))
            })))
            .ip_or_hostname(Some(if host.is_empty() { "localhost" } else { host }))
            .tcp_port(driver::port(&source.port, 3306)?)
            .user(Some(user))
            .pass(password)
            .db_name((!database.is_empty()).then_some(database))
            .tcp_connect_timeout(Some(driver::CONNECT_TIMEOUT))
            // The driver may move a session that started on TCP to a local socket,
            // where `SslOpts` no longer applies: keep required encryption on TCP.
            .prefer_socket(matches!(tls, Tls::Disable | Tls::Prefer));
        // `prefer` and `require` encrypt without checking the certificate, like the
        // `mysql` client's default `ssl-mode=PREFERRED`.
        let unverified = SslOpts::default()
            .with_danger_accept_invalid_certs(true)
            .with_danger_skip_domain_validation(true);
        let ssl = match tls {
            Tls::Disable => None,
            Tls::Prefer | Tls::Require => Some(unverified),
            Tls::VerifyFull => Some(SslOpts::default()),
        };
        let opts = Opts::from(builder.clone().ssl_opts(ssl));
        let (connection, opts) = match open(opts.clone())? {
            Ok(connection) => (connection, opts),
            Err(Error::DriverError(DriverError::TlsNotSupported)) if tls == Tls::Prefer => {
                let plain = Opts::from(builder.ssl_opts(None));
                (open(plain.clone())?.map_err(|e| message(&e))?, plain)
            }
            Err(error) => return Err(message(&error)),
        };
        Ok(Self {
            connection,
            opts,
            refused,
            broken: false,
        })
    }
}

impl Connection for Mysql {
    fn version(&mut self) -> Option<String> {
        let (major, minor, patch) = self.connection.server_version();
        Some(format!("{major}.{minor}.{patch}"))
    }

    fn canceller(&self) -> Canceller {
        let opts = self.opts.clone();
        let id = self.connection.connection_id();
        Arc::new(move || {
            let mut connection = open(opts.clone())?.map_err(|e| message(&e))?;
            connection
                .query_drop(format!("KILL QUERY {id}"))
                .map_err(|e| message(&e))
        })
    }

    fn stream(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String> {
        let result = self.run(sql, pager);
        if self.refused.swap(false, Ordering::Relaxed) {
            // The server waits for the file the transfer never sent.
            self.broken = true;
            return Err(t!("database.error.local_infile").into_owned());
        }
        result
    }

    fn alive(&mut self) -> bool {
        !self.broken && self.connection.ping().is_ok()
    }

    fn retired(&self) -> bool {
        self.broken
    }
}

impl Mysql {
    fn run(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String> {
        let cancel = Connection::canceller(self);
        let mut result = self.connection.query_iter(sql).map_err(|e| message(&e))?;
        let stopped = 'sets: loop {
            let Some(mut set) = result.iter() else {
                break 'sets None;
            };
            let columns = set
                .columns()
                .as_ref()
                .iter()
                .map(|column| column.name_str().into_owned())
                .collect();
            let shown = pager.begin(columns);
            for row in set.by_ref() {
                let row = row.map_err(|e| message(&e))?;
                if !shown {
                    continue;
                }
                let values: Row = row.unwrap().into_iter().map(text).collect();
                if !pager.row(values) {
                    // Dropping the result reads every row left; stop the server first.
                    let cancelled = cancel();
                    if cancelled.is_err() {
                        // Dropping the set would read its rows too.
                        std::mem::forget(set);
                    }
                    break 'sets Some(cancelled);
                }
            }
            if shown {
                pager.end();
            }
        };
        match stopped {
            None => {
                drop(result);
                pager.finish();
                Ok(())
            }
            Some(Ok(())) => Ok(()),
            Some(Err(error)) => {
                // The server goes on with the query and the rest of the script. Reading
                // the rest would wait for all of it, so leave the set and the result
                // unread: the worker drops this connection, which closes its socket
                // without reading, and opens a new one.
                std::mem::forget(result);
                self.broken = true;
                Err(t!("database.error.cancel_failed", error = error).into_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::driver::{Next, Page};
    use super::super::Kind;
    use super::*;

    #[test]
    fn values_turn_into_text() {
        assert_eq!(text(Value::NULL), None);
        assert_eq!(
            text(Value::Bytes(b"za\xc5\xbc".to_vec())).as_deref(),
            Some("zaż")
        );
        assert_eq!(text(Value::Int(-3)).as_deref(), Some("-3"));
        assert_eq!(text(Value::Bytes(vec![0x80])).as_deref(), Some("0x80"));
        assert_eq!(
            text(Value::Bytes(vec![0x81, 0x00])).as_deref(),
            Some("0x8100")
        );
    }

    /// PR #45 review: a client option file that sets SSL is not ignored for a source
    /// saved before the Encryption setting existed.
    #[test]
    fn an_option_file_with_ssl_is_found() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let home = temp.path();
        let file = home.join(".my.cnf");
        std::fs::write(&file, "[client]\n# ssl-mode=DISABLED\nuser=a\n").expect("file");
        // `/etc` may hold a file of its own on the machine that runs the test.
        let found = option_file_with_ssl(Some(home));
        assert_ne!(found.as_deref(), Some(file.to_str().expect("path")));
        std::fs::write(&file, "[client]\nssl-mode=VERIFY_IDENTITY\n").expect("file");
        let found = option_file_with_ssl(Some(home)).expect("found");
        assert!(
            found.ends_with(".my.cnf") || found.starts_with("/etc"),
            "{found}"
        );
    }

    #[test]
    fn connection_errors_are_reported() {
        let source = Source {
            kind: Kind::Mysql,
            host: "127.0.0.1".into(),
            port: "1".into(),
            ..Source::default()
        };
        assert!(Mysql::connect(&source, None).is_err());
    }

    /// A server from `NERUVIK_TEST_MYSQL`, as `host:port:user:password:database`.
    #[test]
    fn runs_for_real_against_a_test_server() {
        let Ok(spec) = std::env::var("NERUVIK_TEST_MYSQL") else {
            eprintln!("NERUVIK_TEST_MYSQL not set, skipping");
            return;
        };
        let parts: Vec<&str> = spec.splitn(5, ':').collect();
        let [host, port, user, password, database] = parts[..] else {
            panic!("NERUVIK_TEST_MYSQL: host:port:user:password:database");
        };
        let source = Source {
            kind: Kind::Mysql,
            host: host.into(),
            port: port.into(),
            user: user.into(),
            database: database.into(),
            ..Source::default()
        };
        let mut mysql = Mysql::connect(&source, Some(password)).expect("connect");
        assert!(mysql.version().is_some());
        let mut rows = Vec::new();
        let mut sink = |page: Page<'_>| {
            rows.extend(page.rows);
            Next::More(10)
        };
        mysql
            .stream(
                "CREATE TEMPORARY TABLE t(id int, name text); INSERT INTO t VALUES (1, NULL); SELECT * FROM t",
                &mut Pager::new(10, &mut sink),
            )
            .expect("script");
        assert_eq!(rows, [vec![Some("1".to_owned()), None]]);
        // Ten million rows: stopping after the first page must not read them all.
        let digits = "(SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9)";
        let tables: Vec<String> = (0..7).map(|i| format!("{digits} t{i}")).collect();
        let sql = format!("SELECT t0.d FROM {}", tables.join(", "));
        let started = std::time::Instant::now();
        let mut pages = 0;
        let mut stop = |_: Page<'_>| {
            pages += 1;
            Next::Stop
        };
        mysql
            .stream(&sql, &mut Pager::new(100, &mut stop))
            .expect("stopped");
        assert_eq!(pages, 1);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        let mut rows = Vec::new();
        let mut sink = |page: Page<'_>| {
            rows.extend(page.rows);
            Next::More(1)
        };
        mysql
            .stream("SELECT 2", &mut Pager::new(1, &mut sink))
            .expect("next query");
        assert_eq!(rows, [vec![Some("2".to_owned())]]);
        // PR #45 review: when `KILL QUERY` cannot be sent, the rows left are not read.
        mysql.opts = Opts::from(OptsBuilder::from_opts(mysql.opts.clone()).tcp_port(1));
        let started = std::time::Instant::now();
        let mut stop = |_: Page<'_>| Next::Stop;
        let error = mysql
            .stream(&sql, &mut Pager::new(100, &mut stop))
            .expect_err("the failed cancel is reported");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "{:?}",
            started.elapsed()
        );
        assert_ne!(error, "");
        assert!(
            mysql.retired() && !mysql.alive(),
            "the session is not reused"
        );
    }
}
