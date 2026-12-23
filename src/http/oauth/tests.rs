use super::{
    Flow, Force, Log, Memory, Store, Token,
    config::{Challenge, ClientAuth, Config, Grant},
    flow::token,
};
use base64::Engine as _;
use sha2::Digest as _;
use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

/// A request the stand-in server saw.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn param(&self, name: &str) -> Option<String> {
        let query = self.path.split_once('?').map_or("", |(_, query)| query);
        url::form_urlencoded::parse(self.body.as_bytes())
            .chain(url::form_urlencoded::parse(query.as_bytes()))
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }
}

/// What the stand-in answers: a status, a body, and a `Location` for redirects.
struct Answer {
    status: u16,
    body: String,
    location: Option<String>,
}

fn json(status: u16, body: &str) -> Answer {
    Answer {
        status,
        body: body.to_owned(),
        location: None,
    }
}

struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
}

impl Server {
    fn start(handler: impl Fn(&Seen, usize) -> Answer + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (log, halt) = (Arc::clone(&seen), Arc::clone(&stop));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if halt.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let Some(request) = read(&stream) else {
                    continue;
                };
                let count = {
                    let mut all = log.lock().expect("the log");
                    all.push(request.clone());
                    all.len()
                };
                let answer = handler(&request, count);
                let mut text = format!(
                    "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    answer.status,
                    answer.body.len()
                );
                if let Some(location) = &answer.location {
                    text.push_str(&format!("Location: {location}\r\n"));
                }
                text.push_str("\r\n");
                text.push_str(&answer.body);
                let mut stream = stream;
                let _ = stream.write_all(text.as_bytes());
            }
        });
        Self { port, seen, stop }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("the log").clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn read(stream: &TcpStream) -> Option<Seen> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let mut words = first.split_whitespace();
    let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
    let mut headers = Vec::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line.trim_end().is_empty() {
            break;
        }
        if let Some((name, value)) = line.trim_end().split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok()?;
            }
            headers.push((name.to_owned(), value.trim().to_owned()));
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Seen {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn config(grant: Grant, server: &Server) -> Config {
    Config {
        name: "test".into(),
        grant,
        auth_url: server.url("/authorize"),
        token_url: server.url("/token"),
        device_url: server.url("/device"),
        redirect_url: String::new(),
        client_id: "kern-ide".into(),
        client_secret: "s3cret-client-value".into(),
        scope: "repo read:user".into(),
        pkce: None,
        client_auth: ClientAuth::Basic,
        username: "ada".into(),
        password: "hunter2-password".into(),
        auth_params: Vec::new(),
        token_params: vec![("audience".into(), "api".into())],
    }
}

/// A clock a test can set.
#[derive(Clone)]
struct Clock(Arc<AtomicU64>);

impl Clock {
    fn at(seconds: u64) -> Self {
        Self(Arc::new(AtomicU64::new(seconds)))
    }

    fn set(&self, seconds: u64) {
        self.0.store(seconds, Ordering::SeqCst);
    }

    fn reader(&self) -> impl Fn() -> u64 + Send + Sync + use<> {
        let seconds = Arc::clone(&self.0);
        move || seconds.load(Ordering::SeqCst)
    }
}

fn nobody(_: &str) {}

fn flow<'a>(
    log: &'a Log,
    browser: &'a (dyn Fn(&str) + Send + Sync),
    now: &'a (dyn Fn() -> u64 + Send + Sync),
) -> Flow<'a> {
    Flow {
        transport: None,
        log,
        browser,
        wait: Duration::from_secs(20),
        now,
        poll: Some(Duration::from_millis(20)),
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .expect("a free port")
}

fn details(log: &Log) -> String {
    log.events()
        .iter()
        .map(|event| format!("{} {}", event.title, event.detail))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn client_credentials_send_the_client_as_basic_or_in_the_body_and_the_token_is_reused() {
    let server = Server::start(|_, _| {
        json(
            200,
            r#"{"access_token":"tok-1","token_type":"Bearer","expires_in":3600}"#,
        )
    });
    let store = Memory::default();
    let mut entry = config(Grant::ClientCredentials, &server);
    let log = Log::default();
    let clock = Clock::at(1_000_000);
    let now = clock.reader();
    let first = token(&entry, "k", &store, &flow(&log, &nobody, &now), Force::No).expect("a token");
    assert_eq!(
        (first.access_token.as_str(), first.expires_at),
        ("tok-1", Some(1_003_600))
    );
    let request = &server.seen()[0];
    let basic = base64::engine::general_purpose::STANDARD.encode("kern-ide:s3cret-client-value");
    assert_eq!(
        request.header("authorization"),
        Some(format!("Basic {basic}").as_str())
    );
    assert_eq!(
        request.param("grant_type").as_deref(),
        Some("client_credentials")
    );
    assert_eq!(request.param("scope").as_deref(), Some("repo read:user"));
    assert_eq!(
        request.param("audience").as_deref(),
        Some("api"),
        "custom parameters go along"
    );
    assert_eq!(request.param("client_secret"), None);
    let again = token(&entry, "k", &store, &flow(&log, &nobody, &now), Force::No).expect("a token");
    assert_eq!(again, first);
    assert_eq!(
        server.seen().len(),
        1,
        "a fresh token is not asked for again"
    );
    entry.client_auth = ClientAuth::Body;
    token(
        &entry,
        "other",
        &store,
        &flow(&log, &nobody, &now),
        Force::No,
    )
    .expect("a token");
    let request = &server.seen()[1];
    assert_eq!(request.header("authorization"), None);
    assert_eq!(request.param("client_id").as_deref(), Some("kern-ide"));
    assert_eq!(
        request.param("client_secret").as_deref(),
        Some("s3cret-client-value")
    );
    let log = details(&log);
    assert!(!log.contains("s3cret-client-value"), "{log}");
    assert!(
        log.contains("client_secret=***") && log.contains("Authorization: Basic ***"),
        "{log}"
    );
}

#[test]
fn an_expired_token_is_refreshed_and_the_refresh_token_is_kept() {
    let server = Server::start(|request, _| {
        if request.param("grant_type").as_deref() == Some("refresh_token") {
            json(200, r#"{"access_token":"tok-2","expires_in":3600}"#)
        } else {
            json(
                200,
                r#"{"access_token":"tok-1","expires_in":60,"refresh_token":"ref-1"}"#,
            )
        }
    });
    let store = Memory::default();
    let entry = config(Grant::ClientCredentials, &server);
    let log = Log::default();
    let clock = Clock::at(2_000_000);
    let now = clock.reader();
    token(&entry, "k", &store, &flow(&log, &nobody, &now), Force::No).expect("a token");
    clock.set(2_000_100);
    let second =
        token(&entry, "k", &store, &flow(&log, &nobody, &now), Force::No).expect("a token");
    assert_eq!(second.access_token, "tok-2");
    assert_eq!(second.refresh_token.as_deref(), Some("ref-1"));
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].param("refresh_token").as_deref(), Some("ref-1"));
    assert_eq!(store.load("k"), Some(second));
    let forced = token(
        &entry,
        "k",
        &store,
        &flow(&log, &nobody, &now),
        Force::Refresh,
    )
    .expect("a token");
    assert_eq!(forced.access_token, "tok-2");
    assert_eq!(
        server.seen().len(),
        3,
        "a forced refresh asks even for a fresh token"
    );
    token(
        &entry,
        "k",
        &store,
        &flow(&log, &nobody, &now),
        Force::Acquire,
    )
    .expect("a token");
    assert_eq!(
        server.seen()[3].param("grant_type").as_deref(),
        Some("client_credentials")
    );
    assert!(!details(&log).contains("ref-1"));
}

#[test]
fn the_password_grant_sends_the_user_and_a_refusal_is_reported() {
    let server = Server::start(|request, _| {
        if request.param("password").as_deref() == Some("hunter2-password") {
            json(200, r#"{"access_token":"tok-p"}"#)
        } else {
            json(
                400,
                r#"{"error":"invalid_grant","error_description":"bad password"}"#,
            )
        }
    });
    let store = Memory::default();
    let mut entry = config(Grant::Password, &server);
    let log = Log::default();
    let now = Clock::at(1_000_000).reader();
    let got = token(&entry, "k", &store, &flow(&log, &nobody, &now), Force::No).expect("a token");
    assert_eq!((got.access_token.as_str(), got.expires_at), ("tok-p", None));
    assert!(
        got.fresh(u64::MAX / 2),
        "a token without an expiry does not expire"
    );
    assert!(!details(&log).contains("hunter2-password"));
    entry.password = "wrong-password".into();
    let error = token(&entry, "x", &store, &flow(&log, &nobody, &now), Force::No).unwrap_err();
    assert_eq!(error, "invalid_grant: bad password");
}

/// Plays the browser: follows the authorization URL, which answers with a redirect to the
/// local port, and visits what it points to.
fn browser_following_redirects(url: &str) {
    let url = url.to_owned();
    std::thread::spawn(move || {
        let _ = reqwest::blocking::get(url);
    });
}

#[test]
fn authorization_code_with_pkce_opens_the_browser_and_exchanges_the_code() {
    let challenge = Arc::new(Mutex::new(String::new()));
    let remembered = Arc::clone(&challenge);
    let port = free_port();
    let server = Server::start(move |request, _| {
        if request.path.starts_with("/authorize") {
            *remembered.lock().expect("a challenge") =
                request.param("code_challenge").unwrap_or_default();
            let state = request.param("state").unwrap_or_default();
            let location = format!("http://localhost:{port}/callback?code=the-code&state={state}");
            return Answer {
                status: 302,
                body: String::new(),
                location: Some(location),
            };
        }
        json(
            200,
            r#"{"access_token":"tok-code","expires_in":3600,"refresh_token":"r"}"#,
        )
    });
    let mut entry = config(Grant::AuthorizationCode, &server);
    entry.pkce = Some(Challenge::Sha256);
    entry.redirect_url = format!("http://localhost:{port}/callback");
    entry.auth_params = vec![("prompt".into(), "consent".into())];
    let store = Memory::default();
    let log = Log::default();
    let now = Clock::at(1_000_000).reader();
    let got = token(
        &entry,
        "k",
        &store,
        &flow(&log, &browser_following_redirects, &now),
        Force::No,
    )
    .expect("a token");
    assert_eq!(got.access_token, "tok-code");
    let seen = server.seen();
    let authorize = &seen[0];
    assert_eq!(authorize.param("response_type").as_deref(), Some("code"));
    assert_eq!(authorize.param("prompt").as_deref(), Some("consent"));
    assert_eq!(
        authorize.param("code_challenge_method").as_deref(),
        Some("S256")
    );
    let exchange = seen.last().expect("the exchange");
    assert_eq!(
        exchange.param("grant_type").as_deref(),
        Some("authorization_code")
    );
    assert_eq!(exchange.param("code").as_deref(), Some("the-code"));
    let verifier = exchange.param("code_verifier").expect("a verifier");
    let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()));
    assert_eq!(
        *challenge.lock().expect("a challenge"),
        expected,
        "the verifier matches the challenge"
    );
    let log = details(&log);
    for secret in [
        "the-code",
        verifier.as_str(),
        "s3cret-client-value",
        expected.as_str(),
    ] {
        assert!(!log.contains(secret), "{secret} leaked into\n{log}");
    }
    assert!(
        log.contains("code=***") && log.contains("code_challenge=***"),
        "{log}"
    );
}

#[test]
fn a_redirect_with_the_wrong_state_is_refused() {
    let port = free_port();
    let server = Server::start(move |_, _| Answer {
        status: 302,
        body: String::new(),
        location: Some(format!(
            "http://localhost:{port}/callback?code=x&state=forged"
        )),
    });
    let mut entry = config(Grant::AuthorizationCode, &server);
    entry.redirect_url = format!("http://localhost:{port}/callback");
    let log = Log::default();
    let now = Clock::at(1_000_000).reader();
    let error = token(
        &entry,
        "k",
        &Memory::default(),
        &flow(&log, &browser_following_redirects, &now),
        Force::No,
    )
    .unwrap_err();
    assert!(error.contains("state"), "{error}");
}

#[test]
fn nobody_finishing_the_sign_in_ends_in_a_timeout() {
    let server = Server::start(|_, _| json(200, "{}"));
    let mut entry = config(Grant::AuthorizationCode, &server);
    entry.redirect_url = format!("http://localhost:{}/callback", free_port());
    let log = Log::default();
    let now = Clock::at(1_000_000).reader();
    let mut waiting = flow(&log, &nobody, &now);
    waiting.wait = Duration::from_millis(300);
    let error = token(&entry, "k", &Memory::default(), &waiting, Force::No).unwrap_err();
    assert!(
        error.contains("0 s") || error.contains("sign-in"),
        "{error}"
    );
}

#[test]
fn the_implicit_grant_takes_the_token_from_the_fragment_through_the_local_page() {
    let port = free_port();
    let server = Server::start(|_, _| json(404, "{}"));
    let mut entry = config(Grant::Implicit, &server);
    entry.redirect_url = format!("http://localhost:{port}/callback");
    let log = Log::default();
    // The browser keeps `#access_token=…` to itself; the page the app serves moves it into
    // the query, which is what this stand-in does by hand.
    let browser = move |url: &str| {
        let state = url::Url::parse(url)
            .expect("a URL")
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map_or_default(|(_, value)| value.into_owned());
        std::thread::spawn(move || {
            let page = reqwest::blocking::get(format!("http://localhost:{port}/callback"))
                .and_then(reqwest::blocking::Response::text)
                .unwrap_or_default();
            assert!(page.contains("location.hash"), "{page}");
            let _ = reqwest::blocking::get(format!(
                "http://localhost:{port}/callback?access_token=tok-imp&token_type=bearer&expires_in=60&state={state}"
            ));
        });
    };
    let clock = Clock::at(3_000_000);
    let now = clock.reader();
    let got = token(
        &entry,
        "k",
        &Memory::default(),
        &flow(&log, &browser, &now),
        Force::No,
    )
    .expect("a token");
    assert_eq!(
        (got.access_token.as_str(), got.expires_at),
        ("tok-imp", Some(3_000_060))
    );
    assert!(
        server
            .seen()
            .iter()
            .all(|seen| !seen.path.starts_with("/token"))
    );
    assert!(!details(&log).contains("tok-imp"));
}

#[test]
fn the_device_grant_shows_the_code_and_polls_until_the_device_is_approved() {
    let polls = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&polls);
    let server2 = Server::start(move |request, _| {
        if request.path.starts_with("/device") {
            return json(
                200,
                r#"{"device_code":"dev-secret-code","user_code":"WDJB-MJHT","verification_uri":"https://example.com/device","expires_in":60}"#,
            );
        }
        if counted.fetch_add(1, Ordering::SeqCst) < 2 {
            json(400, r#"{"error":"authorization_pending"}"#)
        } else {
            json(200, r#"{"access_token":"tok-dev"}"#)
        }
    });
    let entry = config(Grant::DeviceAuthorization, &server2);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&opened);
    let browser = move |url: &str| sink.lock().expect("urls").push(url.to_owned());
    let log = Log::default();
    let now = Clock::at(1_000_000).reader();
    let got = token(
        &entry,
        "k",
        &Memory::default(),
        &flow(&log, &browser, &now),
        Force::No,
    )
    .expect("a token");
    assert_eq!(got.access_token, "tok-dev");
    assert_eq!(
        polls.load(Ordering::SeqCst),
        3,
        "two pending answers, then the token"
    );
    assert_eq!(
        *opened.lock().expect("urls"),
        ["https://example.com/device"]
    );
    let log = details(&log);
    assert!(
        log.contains("WDJB-MJHT") && !log.contains("dev-secret-code"),
        "{log}"
    );
    let device = &server2.seen()[0];
    assert_eq!(device.param("client_id").as_deref(), Some("kern-ide"));
    assert_eq!(device.method, "POST");
}

#[test]
fn tokens_keep_their_fields_through_the_store() {
    let kept = Token {
        access_token: "a".into(),
        token_type: "Bearer".into(),
        refresh_token: Some("r".into()),
        expires_at: Some(5),
        scope: None,
    };
    let text = serde_json::to_string(&kept).expect("json");
    assert_eq!(serde_json::from_str::<Token>(&text).expect("a token"), kept);
    assert!(!kept.fresh(5) && !kept.fresh(4 + 30) && !kept.fresh(0));
}
