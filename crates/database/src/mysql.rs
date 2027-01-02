//! MySQL and MariaDB over the text protocol: values arrive as the server prints them.

use super::driver::{self, Canceller, Connection, Pager, Row};
use super::{Source, Tls};

#[path = "mysql_workspace.rs"]
mod workspace;
use mysql::prelude::Queryable;
use mysql::{Conn, DriverError, Error, LocalInfileHandler, Opts, OptsBuilder, SslOpts, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
pub(crate) use workspace::workspace;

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

/// Setup attempts that run, on threads of their own: a slot is reserved before one
/// starts and released when it ends, whether the caller still waits or not. A silent
/// server cannot cost more threads and sockets than there are slots.
struct Attempts {
    running: AtomicUsize,
    max: usize,
}

impl Attempts {
    const fn new(max: usize) -> Self {
        Self {
            running: AtomicUsize::new(0),
            max,
        }
    }

    fn reserve(&self) -> bool {
        self.running
            .try_update(Ordering::AcqRel, Ordering::Acquire, |running| {
                (running < self.max).then_some(running + 1)
            })
            .is_ok()
    }

    fn release(&self) {
        self.running.fetch_sub(1, Ordering::AcqRel);
    }
}

static ATTEMPTS: Attempts = Attempts::new(8);

/// Opens a connection, giving up when the server accepts TCP but never finishes the
/// handshake: the driver has no deadline for that, and the interface cannot cancel it.
/// An abandoned attempt ends on its own thread when the server answers or hangs up.
/// Queries keep having no time limit.
fn open(opts: Opts) -> Result<Result<Conn, Error>, String> {
    open_within(opts, driver::SETUP_TIMEOUT, &ATTEMPTS)
}

fn open_within(
    opts: Opts,
    limit: Duration,
    attempts: &'static Attempts,
) -> Result<Result<Conn, Error>, String> {
    let timeout = || {
        t!(
            "database.error.setup_timeout",
            seconds = limit.as_secs().max(1)
        )
        .into_owned()
    };
    if !attempts.reserve() {
        return Err(timeout());
    }
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(Conn::new(opts));
        attempts.release();
    });
    receiver.recv_timeout(limit).map_err(|_| timeout())
}

/// Stops the statement of connection `id` from a connection of its own, which the
/// driver itself gives up on when the server goes quiet.
fn kill_query(
    opts: &Opts,
    id: u32,
    limit: Duration,
    attempts: &'static Attempts,
) -> Result<(), String> {
    let opts = Opts::from(
        OptsBuilder::from_opts(opts.clone())
            .read_timeout(Some(limit))
            .write_timeout(Some(limit)),
    );
    let mut connection = open_within(opts, limit, attempts)?.map_err(|e| message(&e))?;
    connection
        .query_drop(format!("KILL QUERY {id}"))
        .map_err(|e| message(&e))
}

/// Whether a script asks for `LOCAL INFILE`, as `LOAD DATA LOCAL INFILE` and `LOAD XML
/// LOCAL INFILE` do. Comments and quoted text are left out; the words may be separated
/// by anything else, and a false alarm only refuses a statement explicitly.
fn mentions_local_infile(sql: &str) -> bool {
    // `NO_BACKSLASH_ESCAPES` can be set by the script itself, and then a backslash does
    // not escape a quote: the text is read both ways, and either finding refuses it.
    scans_local_infile(sql, true) || scans_local_infile(sql, false)
}

fn scans_local_infile(sql: &str, backslash_escapes: bool) -> bool {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        let skipped = match c {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                // `/*! ... */` and `/*M! ... */` are run by MySQL and MariaDB: the
                // words inside count. Any other block comment is skipped.
                let executed = match chars.peek() {
                    Some('!') => {
                        chars.next();
                        true
                    }
                    Some('M') => {
                        let mut ahead = chars.clone();
                        ahead.next();
                        let marked = ahead.peek() == Some(&'!');
                        if marked {
                            chars = ahead;
                            chars.next();
                        }
                        marked
                    }
                    _ => false,
                };
                if executed {
                    // Digits of a version limit, as in `/*!80000 ... */`, are not words.
                    while chars.peek().is_some_and(char::is_ascii_digit) {
                        chars.next();
                    }
                    if !word.is_empty() {
                        words.push(std::mem::take(&mut word));
                    }
                    continue;
                }
                let mut previous = ' ';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
                true
            }
            '#' => {
                chars.by_ref().find(|next| *next == '\n');
                true
            }
            // A comment needs a blank or control character after the dashes.
            '-' if chars.peek() == Some(&'-')
                && chars
                    .clone()
                    .nth(1)
                    .is_none_or(|next| next.is_whitespace() || next.is_control()) =>
            {
                chars.by_ref().find(|next| *next == '\n');
                true
            }
            '\'' | '"' | '`' => {
                while let Some(next) = chars.next() {
                    if next == '\\' && c != '`' && backslash_escapes {
                        chars.next();
                    } else if next == c {
                        break;
                    }
                }
                true
            }
            _ => false,
        };
        if !skipped && (c.is_ascii_alphanumeric() || c == '_') {
            word.push(c.to_ascii_lowercase());
        } else if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    words.push(word);
    words
        .windows(2)
        .any(|pair| pair[0] == "local" && pair[1] == "infile")
}

/// How many levels of `!include` the check follows, as many as the client's parser.
const INCLUDE_DEPTH: u8 = 10;

/// Whether an option file, or one it includes with `!include` or `!includedir`, sets
/// how the server is verified.
fn file_sets_ssl(file: &Path, depth: u8) -> bool {
    // `.mylogin.cnf` is encrypted: its presence is all that can be told.
    if file.ends_with(".mylogin.cnf") {
        return file.is_file();
    }
    // A file that is missing is not read by the client either; one that cannot be
    // read, or read as text, may still hold an option, which the client parses byte
    // by byte: it is assumed to.
    let text = match std::fs::read(file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    text.lines().any(|line| {
        let line = line.trim();
        // Included files nested deeper than this follows are assumed to set SSL: the
        // old client may read them, and it is better to ask than to guess.
        if let Some(path) = line.strip_prefix("!includedir") {
            return depth == 0 || directory_sets_ssl(Path::new(path.trim()), depth - 1);
        }
        if let Some(path) = line.strip_prefix("!include") {
            return depth == 0 || file_sets_ssl(Path::new(path.trim()), depth - 1);
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with(['#', ';']) {
            return false;
        }
        // `loose-ssl-mode` is the same option, which the client does not fail on.
        let name = lower
            .strip_prefix("loose-")
            .or_else(|| lower.strip_prefix("loose_"))
            .unwrap_or(&lower);
        name.starts_with("ssl")
    })
}

fn directory_sets_ssl(directory: &Path, depth: u8) -> bool {
    // A directory the client skips as missing sets nothing; one that cannot be listed
    // or read entry by entry may hold a file that does, and is assumed to.
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "cnf") && file_sets_ssl(&path, depth) {
                    return true;
                }
            }
            Err(_) => return true,
        }
    }
    false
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
        .find(|file| file_sets_ssl(file, INCLUDE_DEPTH))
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
        Arc::new(move || kill_query(&opts, id, driver::SETUP_TIMEOUT, &ATTEMPTS))
    }

    fn stream(&mut self, sql: &str, pager: &mut Pager<'_>) -> Result<(), String> {
        // Refused before anything is sent: the connection stays as it is.
        if mentions_local_infile(sql) {
            return Err(t!("database.error.local_infile").into_owned());
        }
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
                let row = match row {
                    Ok(row) => row,
                    Err(error) => {
                        if self.refused.load(Ordering::Relaxed) {
                            // The server waits for a file that is never sent: reading on,
                            // which dropping the set and the result would do, blocks.
                            std::mem::forget(set);
                            std::mem::forget(result);
                        }
                        return Err(message(&error));
                    }
                };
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
    use super::super::Kind;
    use super::super::driver::{Next, Page};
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
        std::fs::write(&file, "[client]\nloose-ssl-mode=VERIFY_IDENTITY\n").expect("file");
        assert!(
            file_sets_ssl(&file, INCLUDE_DEPTH),
            "a loose- option counts"
        );
        std::fs::write(&file, "[client]\nuser=a\n").expect("file");
        assert!(!file_sets_ssl(&file, INCLUDE_DEPTH));
        // A byte that is not UTF-8 in a comment does not hide a later option.
        std::fs::write(&file, b"[client]\n# caf\xe9\nssl-mode=VERIFY_IDENTITY\n").expect("file");
        assert!(file_sets_ssl(&file, INCLUDE_DEPTH), "invalid UTF-8");
        // A file that cannot be read is assumed to set SSL; a missing one is not.
        std::fs::remove_file(&file).expect("remove");
        assert!(!file_sets_ssl(&file, INCLUDE_DEPTH), "missing");
        std::fs::create_dir(&file).expect("a directory in its place");
        assert!(file_sets_ssl(&file, INCLUDE_DEPTH), "unreadable");
        std::fs::remove_dir(&file).expect("remove");
        std::fs::write(&file, "[client]\nuser=a\n").expect("file");
        // An included file counts, as the old client read it.
        let extra = home.join("extra.cnf");
        std::fs::write(&extra, "[client]\nssl-ca=/ca.pem\n").expect("file");
        std::fs::write(&file, format!("[client]\n!include {}\n", extra.display())).expect("file");
        assert!(file_sets_ssl(&file, INCLUDE_DEPTH));
        let directory = home.join("conf.d");
        std::fs::create_dir(&directory).expect("directory");
        std::fs::write(directory.join("tls.cnf"), "ssl-mode=REQUIRED\n").expect("file");
        std::fs::write(&file, format!("!includedir {}\n", directory.display())).expect("file");
        assert!(file_sets_ssl(&file, INCLUDE_DEPTH));
        // A directory that is missing is skipped; one that cannot be listed is assumed
        // to hold a setting (here, a file in the directory's place).
        std::fs::write(
            &file,
            format!("!includedir {}\n", home.join("none").display()),
        )
        .expect("file");
        assert!(!file_sets_ssl(&file, INCLUDE_DEPTH), "missing directory");
        std::fs::write(&file, format!("!includedir {}\n", extra.display())).expect("file");
        assert!(file_sets_ssl(&file, INCLUDE_DEPTH), "unreadable directory");
        // A chain of includes is followed to its end, and past the limit SSL is assumed.
        let chain = |links: usize, last: &str| {
            let files: Vec<_> = (0..=links)
                .map(|i| home.join(format!("link{i}.cnf")))
                .collect();
            for (i, link) in files.iter().enumerate() {
                let text = match files.get(i + 1) {
                    Some(next) => format!("!include {}\n", next.display()),
                    None => last.to_owned(),
                };
                std::fs::write(link, text).expect("file");
            }
            files[0].clone()
        };
        assert!(file_sets_ssl(&chain(8, "ssl-ca=/ca.pem\n"), INCLUDE_DEPTH));
        assert!(!file_sets_ssl(&chain(8, "user=a\n"), INCLUDE_DEPTH));
        assert!(
            file_sets_ssl(&chain(20, "user=a\n"), INCLUDE_DEPTH),
            "too deep to follow"
        );
    }

    fn silent_server() -> (std::net::TcpListener, Opts) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        let opts = Opts::from(
            OptsBuilder::new()
                .ip_or_hostname(Some("127.0.0.1"))
                .tcp_port(port),
        );
        (listener, opts)
    }

    fn attempts(max: usize) -> &'static Attempts {
        Box::leak(Box::new(Attempts::new(max)))
    }

    /// Waits until no attempt is left running.
    fn idle(attempts: &Attempts) -> bool {
        for _ in 0..100 {
            if attempts.running.load(Ordering::SeqCst) == 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// PR #45 review: a server that accepts TCP and never greets is given up on, and
    /// the attempt stops counting once the server hangs up.
    #[test]
    fn a_silent_server_is_given_up_on() {
        let (listener, opts) = silent_server();
        let slots = attempts(8);
        let started = std::time::Instant::now();
        let outcome = open_within(opts, Duration::from_millis(300), slots);
        assert!(outcome.is_err(), "no greeting, no connection");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(slots.running.load(Ordering::SeqCst), 1, "still waiting");
        let (silent, _) = listener.accept().expect("the attempt connected");
        drop(silent);
        assert!(idle(slots), "the abandoned attempt ended with the hang-up");
    }

    /// PR #45 review: concurrent attempts cannot exceed the slots, as a slot is reserved
    /// before the attempt starts.
    #[test]
    fn concurrent_attempts_to_a_silent_server_are_limited() {
        let (listener, opts) = silent_server();
        let slots = attempts(3);
        let callers: Vec<_> = (0..8)
            .map(|_| {
                let opts = opts.clone();
                std::thread::spawn(move || open_within(opts, Duration::from_millis(300), slots))
            })
            .collect();
        for caller in callers {
            assert!(caller.join().expect("caller").is_err());
        }
        listener.set_nonblocking(true).expect("non-blocking");
        let mut held = Vec::new();
        while let Ok((silent, _)) = listener.accept() {
            held.push(silent);
        }
        assert_eq!(held.len(), 3, "no more attempts than slots");
        drop(held);
        assert!(idle(slots));
    }

    /// PR #45 review: the connection that cancels gives up on a silent server by itself.
    #[test]
    fn a_silent_server_does_not_hold_the_cancel_connection() {
        let (listener, opts) = silent_server();
        let slots = attempts(8);
        let started = std::time::Instant::now();
        let outcome = kill_query(&opts, 1, Duration::from_millis(300), slots);
        assert!(outcome.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
        // The server stays connected and silent: the driver's own timeout ends the attempt.
        let (_silent, _) = listener.accept().expect("the attempt connected");
        assert!(idle(slots), "the attempt ended without a hang-up");
    }

    /// PR #45 review: a script that asks for a local file is refused before it is sent,
    /// wherever the request is in the script.
    #[test]
    fn a_local_infile_request_is_found() {
        for sql in [
            "LOAD DATA LOCAL INFILE '/etc/passwd' INTO TABLE t",
            "SELECT 1; load  data\nlocal /* x */ infile 'f' into table t",
            "LOAD XML LOCAL INFILE 'f' INTO TABLE t",
            "SELECT 1; LOAD DATA /*! LOCAL */ INFILE '/nonexistent' INTO TABLE t",
            "LOAD DATA /*!80000 LOCAL INFILE */ 'f' INTO TABLE t",
            "LOAD DATA /*M! LOCAL */ INFILE 'f' INTO TABLE t",
            "LOAD DATA --LOCAL INFILE 'f' INTO TABLE t",
            r"SELECT '\'; LOAD DATA LOCAL INFILE '/nonexistent' INTO TABLE t",
        ] {
            assert!(mentions_local_infile(sql), "{sql}");
        }
        for sql in [
            "LOAD DATA INFILE '/var/f' INTO TABLE t",
            "SELECT 'local infile', `local infile` FROM t -- local infile\n",
            "SELECT 1 /* local infile */",
            "SELECT 1 /*x! local infile */",
            "SELECT 1 /*! 1 */ -- local infile",
        ] {
            assert!(!mentions_local_infile(sql), "{sql}");
        }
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
        // PR #45 review: a `LOAD DATA LOCAL INFILE`, alone or after another statement, is
        // refused before it is sent, so the server never waits for a file.
        for script in [
            "LOAD DATA LOCAL INFILE '/nonexistent' INTO TABLE l",
            r"SELECT '\'; LOAD DATA LOCAL INFILE '/nonexistent' INTO TABLE l",
            "CREATE TEMPORARY TABLE l(x int); LOAD DATA LOCAL INFILE '/nonexistent' INTO TABLE l",
            "SELECT 1; CREATE TEMPORARY TABLE l(x int); LOAD DATA LOCAL INFILE '/nonexistent' INTO TABLE l",
        ] {
            let mut again = Mysql::connect(&source, Some(password)).expect("connect");
            let mut skip = |_: Page<'_>| Next::More(10);
            let started = std::time::Instant::now();
            let error = again
                .stream(script, &mut Pager::new(10, &mut skip))
                .expect_err("refused");
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            assert_eq!(error, t!("database.error.local_infile"), "{script}");
            // Refused before it is sent: the session is still usable.
            assert!(again.alive(), "{script}");
        }
        // The same with the mode set on the session beforehand, by a script of its own.
        let mut again = Mysql::connect(&source, Some(password)).expect("connect");
        let mut skip = |_: Page<'_>| Next::More(10);
        again
            .stream(
                "SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_BACKSLASH_ESCAPES')",
                &mut Pager::new(10, &mut skip),
            )
            .expect("mode set");
        let started = std::time::Instant::now();
        let error = again
            .stream(
                r"SELECT '\'; LOAD DATA LOCAL INFILE '/nonexistent' INTO TABLE l",
                &mut Pager::new(10, &mut skip),
            )
            .expect_err("refused");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(error, t!("database.error.local_infile"));
        assert!(again.alive());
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
