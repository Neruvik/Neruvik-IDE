//! Sends a request and keeps the response in parts.

#[cfg(test)]
use super::network::ProxyMode;
use super::{
    body_file::{self, Stored},
    cookies::Jar,
    digest::Challenge,
    network::Network,
    plugin,
    syntax::{Request, Save},
};
#[cfg(test)]
use reqwest::header::HeaderValue;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Instant, SystemTime},
};

#[cfg(test)]
use neruvik_http::transport::DEFAULT_TIMEOUT;

/// What came back, with how long it took.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    /// The start of the body, up to [`body_file::MEMORY_LIMIT`] bytes; the scripts, the captures
    /// and the view read it. The whole body is in [`Response::stored`].
    pub body: Vec<u8>,
    /// The file the body was streamed to, when it was read from the network.
    pub stored: Option<Stored>,
    pub elapsed_ms: u128,
    pub started: SystemTime,
    /// The `Cookie` header that went with the request, from the jar and the file.
    pub sent_cookie: Option<String>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// How many bytes the body has, which can be more than [`Response::body`] holds.
    pub fn size(&self) -> u64 {
        self.stored
            .as_ref()
            .map_or(self.body.len() as u64, |stored| stored.size)
    }

    /// Whether [`Response::body`] holds only the start of the body.
    pub fn is_partial(&self) -> bool {
        self.size() > self.body.len() as u64
    }

    /// What the body is, going by its type and its start.
    pub fn kind(&self) -> body_file::Kind {
        body_file::kind(self.header("content-type"), &self.body)
    }

    /// The text the view lays out: the whole body when it is small, otherwise its start; none
    /// for an image or a file.
    pub fn shown_text(&self) -> String {
        if self.kind() != body_file::Kind::Text {
            return String::new();
        }
        if self.size() <= body_file::FULL_VIEW_LIMIT {
            return super::format::pretty_body(&self.text(), self.header("content-type"));
        }
        let mut end = self.body.len().min(body_file::PREVIEW_LIMIT);
        // Whole lines, and no half of a character.
        if let Some(line) = self.body[..end].iter().rposition(|byte| *byte == b'\n') {
            end = line;
        }
        String::from_utf8_lossy(&self.body[..end]).into_owned()
    }

    /// The status line, the headers and the body, as shown in the dock.
    pub fn display(&self) -> String {
        let headers: Vec<String> = self
            .headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        format!(
            "HTTP {} {} · {} ms · {}\n\n{}\n\n{}",
            self.status,
            self.reason,
            self.elapsed_ms,
            body_file::size_text(self.size()),
            headers.join("\n"),
            self.shown_text()
        )
    }
}

/// What came back: the whole response, or the start of an endless one.
pub enum Reply {
    Whole(Response),
    /// A `text/event-stream` response: its status and headers are in, its body is still coming.
    Stream(Opened),
}

impl Reply {
    fn head_mut(&mut self) -> &mut Response {
        match self {
            Self::Whole(response) => response,
            Self::Stream(opened) => &mut opened.head,
        }
    }
}

/// A response whose body is read as it arrives, with no limit on its size or its length in time.
pub struct Opened {
    /// The status and the headers, with an empty body.
    pub head: Response,
    body: Box<dyn Read + Send>,
    session: Option<plugin::Session>,
}

/// One piece of a streamed body.
pub enum Chunk {
    Data(Vec<u8>),
    /// The server closed the stream.
    End,
    Failed(String),
}

/// The body of a stream, read by a thread of its own and handed over piece by piece.
///
/// reqwest's blocking client cannot wait for a read for less than its request timeout, and a
/// timed-out wait is not an error for a stream. So the thread reads, and the reader of the
/// pieces waits for them for a short time, which is how it notices that it was told to stop.
pub struct Chunks {
    pub pieces: mpsc::Receiver<Chunk>,
    stop: Arc<AtomicBool>,
    session: Option<plugin::Session>,
}

impl Chunks {
    /// Ends the thread at its next wake-up, which closes the connection. A server that is
    /// silent keeps the connection until the request's timeout (`# @timeout`, 60 s by
    /// default) or its next event.
    pub fn stop(&self) {
        if !self.stop.swap(true, Ordering::SeqCst)
            && let Some(session) = self.session.clone()
        {
            std::thread::spawn(move || session.close());
        }
    }
}

impl Drop for Chunks {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Opened {
    /// Gives up on the body, which closes the connection, and keeps the status and the headers.
    pub fn into_head(self) -> Response {
        self.head
    }

    /// Starts reading the body.
    pub fn chunks(self) -> Chunks {
        let (sender, pieces) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let mut body = self.body;
        let session = self.session;
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            while !stopped.load(Ordering::SeqCst) {
                let piece = match body.read(&mut buffer) {
                    Ok(0) => Chunk::End,
                    Ok(read) => Chunk::Data(buffer[..read].to_vec()),
                    // The wait ran out and nothing arrived: wait on, the stream is not over.
                    Err(error) if is_timeout(&error) => continue,
                    Err(error) => Chunk::Failed(error.to_string()),
                };
                let last = !matches!(piece, Chunk::Data(_));
                if sender.send(piece).is_err() || last {
                    break;
                }
            }
        });
        Chunks {
            pieces,
            stop,
            session,
        }
    }
}

/// Whether a read failed only because the request's timeout ran out while the server was silent.
/// reqwest reports that as a `decode` error with the timeout as its source, in an `io::Error`
/// of kind `Other`.
fn is_timeout(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::TimedOut
        || error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout)
}

/// Whether a response is a server-sent event stream: a success whose `Content-Type` says so.
fn is_event_stream(status: reqwest::StatusCode, headers: &[(String, String)]) -> bool {
    status.is_success()
        && headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .and_then(|(_, value)| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"))
}

/// The cookie store of one request: it gives out every cookie of the jar, and takes in the
/// cookies of the responses unless the request says `# @no-cookie-jar`.
#[cfg(test)]
struct Recorder {
    jar: Arc<Jar>,
    save: bool,
}

#[cfg(test)]
impl reqwest::cookie::CookieStore for Recorder {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
        if self.save {
            let texts: Vec<&str> = headers.filter_map(|value| value.to_str().ok()).collect();
            self.jar.store(texts, url);
        }
    }

    fn cookies(&self, url: &url::Url) -> Option<HeaderValue> {
        self.jar
            .header(url)
            .and_then(|text| HeaderValue::from_str(&text).ok())
    }
}

/// What the client needs besides the request: the network settings, and the cookie jar
/// with the file it is saved in.
#[derive(Clone, Default)]
pub struct Transport {
    pub(super) client: Option<neruvik_plugin_host::Client>,
    pub network: Network,
    pub jar: Option<(Arc<Jar>, PathBuf)>,
    /// Where a body is written while it arrives; the temporary folder when none is given.
    pub spool: Option<PathBuf>,
}

impl Transport {
    fn spool_dir(&self) -> PathBuf {
        self.spool
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("neruvik-http"))
    }
}

#[cfg(test)]
fn client(request: &Request, transport: &Transport) -> Result<reqwest::blocking::Client, String> {
    let directives = &request.directives;
    let redirects = if directives.no_redirect {
        reqwest::redirect::Policy::none()
    } else {
        reqwest::redirect::Policy::limited(10)
    };
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(directives.timeout.unwrap_or(DEFAULT_TIMEOUT))
        .connect_timeout(directives.connection_timeout.unwrap_or(DEFAULT_TIMEOUT))
        .redirect(redirects);
    let network = &transport.network;
    builder = match network.proxy.build()? {
        Some(proxy) => builder.proxy(proxy),
        None if network.proxy.mode == ProxyMode::Direct => builder.no_proxy(),
        None => builder,
    };
    if !network.ssl.verify_host {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if let Some(identity) = network.ssl.identity()? {
        builder = builder.identity(identity);
    }
    if let Some((jar, _)) = &transport.jar {
        builder = builder.cookie_provider(Arc::new(Recorder {
            jar: Arc::clone(jar),
            save: !directives.no_cookie_jar,
        }));
    }
    builder
        .build()
        .map_err(|e| t!("http.error.client", error = chain(&e)).into_owned())
}

/// The explicit `Cookie` header with the cookies of the jar that it does not name itself.
fn merged_cookie(explicit: &str, jar: &str) -> String {
    let named: Vec<&str> = explicit
        .split(';')
        .filter_map(|pair| pair.split_once('=').map(|(name, _)| name.trim()))
        .collect();
    let extra = jar.split("; ").filter(|pair| {
        pair.split_once('=')
            .is_some_and(|(name, _)| !named.contains(&name))
    });
    std::iter::once(explicit.trim())
        .chain(extra)
        .collect::<Vec<_>>()
        .join("; ")
}

/// The `Cookie` header a request sends for `url`: the cookies it names itself, then the cookies
/// of the jar that it does not name. Without a header of its own, the jar's alone.
pub(super) fn cookie_header(
    headers: &[(String, String)],
    jar: Option<&Jar>,
    url: &url::Url,
) -> Option<String> {
    let from_jar = jar.and_then(|jar| jar.header(url));
    let explicit = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .map(|(_, value)| value.as_str());
    match (explicit, from_jar) {
        (Some(explicit), Some(jar)) => Some(merged_cookie(explicit, &jar)),
        (Some(explicit), None) => Some(explicit.to_owned()),
        (None, jar) => jar,
    }
}

/// Sends `request` and waits for the whole response, with the default network settings and
/// no cookie jar.
///
/// # Errors
///
/// Fails when the URL or method is not usable, or the connection fails.
#[cfg(test)]
pub fn send(request: &Request) -> Result<Response, String> {
    send_with(request, &Transport::default())
}

/// Sends `request` through `transport` and waits for the whole response. A stream is not
/// followed: only its status and headers are returned and the connection is closed.
///
/// # Errors
///
/// As [`send`], and when the proxy or the certificate cannot be used.
#[cfg(test)]
pub fn send_with(request: &Request, transport: &Transport) -> Result<Response, String> {
    Ok(match send_reply(request, transport)? {
        Reply::Whole(response) => response,
        Reply::Stream(opened) => opened.head,
    })
}

/// Sends `request` through `transport`: the cookies of the jar go with it, the cookies of the
/// response are kept, and a digest challenge is answered. An event stream is handed back as
/// soon as its headers are in.
///
/// # Errors
///
/// Fails when the URL or method is not usable, the connection fails, or the body cannot be
/// written to disk.
pub fn send_reply(request: &Request, transport: &Transport) -> Result<Reply, String> {
    let url = url::Url::parse(&request.url)
        .map_err(|e| t!("http.error.url", url = request.url, error = e).into_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(t!("http.error.scheme").into_owned());
    }
    #[cfg(test)]
    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|e| t!("http.error.method", error = e).into_owned())?;
    #[cfg(test)]
    let embedded = transport
        .client
        .is_none()
        .then(|| client(request, transport))
        .transpose()?;
    let jar_cookie = transport.jar.as_ref().and_then(|(jar, _)| jar.header(&url));
    let explicit = request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .map(|(_, value)| value.as_str());
    let cookie = match (explicit, &jar_cookie) {
        (Some(explicit), Some(jar)) => Some(merged_cookie(explicit, jar)),
        (Some(explicit), None) => Some(explicit.to_owned()),
        (None, _) => None,
    };
    let attempt = |authorization: Option<String>| {
        if let Some(client) = &transport.client {
            return exchange_plugin(
                client.clone(),
                request,
                transport,
                cookie.as_deref(),
                authorization,
            );
        }
        #[cfg(test)]
        if let Some(client) = &embedded {
            return exchange(
                client,
                request,
                &url,
                &method,
                cookie.as_deref(),
                authorization,
                &transport.spool_dir(),
            );
        }
        Err(t!("http.error.plugin_missing").into_owned())
    };
    let mut reply = attempt(None)?;
    if let Some((user, password)) = &request.digest
        && reply.head_mut().status == 401
        && let Some(challenge) = reply
            .head_mut()
            .header("www-authenticate")
            .and_then(Challenge::parse)
    {
        let uri = match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        };
        let answer = challenge.answer(user, password, &request.method, &uri);
        if let Reply::Whole(Response {
            stored: Some(first),
            ..
        }) = &reply
        {
            let _ = fs::remove_file(&first.path);
        }
        reply = attempt(Some(answer))?;
    }
    reply.head_mut().sent_cookie = cookie.or(jar_cookie);
    if let Some((jar, path)) = &transport.jar {
        // A jar that cannot be written is not worth failing the request for.
        let _ = jar.save(path);
    }
    Ok(reply)
}

fn exchange_plugin(
    client: neruvik_plugin_host::Client,
    request: &Request,
    transport: &Transport,
    cookie: Option<&str>,
    authorization: Option<String>,
) -> Result<Reply, String> {
    let mut headers: Vec<_> = request
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("cookie"))
        .cloned()
        .collect();
    if let Some(cookie) = cookie {
        headers.push(("Cookie".into(), cookie.into()));
    }
    if let Some(authorization) = authorization {
        headers.push(("Authorization".into(), authorization));
    }
    let started = SystemTime::now();
    let clock = Instant::now();
    let (head, body) = plugin::open(client, request, transport, headers)?;
    let mut response = Response {
        version: head.version,
        status: head.status,
        reason: head.reason,
        headers: head.headers,
        body: Vec::new(),
        stored: None,
        elapsed_ms: head.elapsed_ms,
        started,
        sent_cookie: None,
    };
    if is_event_stream(
        reqwest::StatusCode::from_u16(head.status).unwrap_or_default(),
        &response.headers,
    ) {
        return Ok(Reply::Stream(Opened {
            head: response,
            session: Some(body.session()),
            body: Box::new(body),
        }));
    }
    let limits = (body_file::MEMORY_LIMIT, body_file::SAVE_LIMIT);
    let (body, stored) = body_file::receive(body, &transport.spool_dir(), limits)
        .map_err(|error| t!("http.error.read", error = error).into_owned())?;
    response.body = body;
    response.stored = Some(stored);
    response.elapsed_ms = clock.elapsed().as_millis();
    Ok(Reply::Whole(response))
}

/// An error with every cause behind it: `builder error: bad certificate`.
#[cfg(test)]
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// What went wrong with a request: the innermost cause (`connection refused`), which says
/// more than reqwest's own `error sending request`, and the host and port it was sent to.
#[cfg(test)]
fn cause(error: &reqwest::Error, url: &url::Url) -> String {
    let mut root: &dyn std::error::Error = error;
    while let Some(source) = root.source() {
        root = source;
    }
    let text = if std::ptr::addr_eq(root, error) {
        error.to_string()
    } else {
        root.to_string()
    };
    match (url.host_str(), url.port_or_known_default()) {
        (Some(host), Some(port)) => format!("{text} ({host}:{port})"),
        _ => text,
    }
}

/// One round trip.
#[cfg(test)]
fn exchange(
    client: &reqwest::blocking::Client,
    request: &Request,
    url: &url::Url,
    method: &reqwest::Method,
    cookie: Option<&str>,
    authorization: Option<String>,
    spool: &Path,
) -> Result<Reply, String> {
    let mut builder = client.request(method.clone(), url.clone());
    for (name, value) in &request.headers {
        if !name.eq_ignore_ascii_case("cookie") {
            builder = builder.header(name, value);
        }
    }
    if let Some(cookie) = cookie {
        builder = builder.header("Cookie", cookie);
    }
    if let Some(authorization) = authorization {
        builder = builder.header("Authorization", authorization);
    }
    if !request.body.is_empty() {
        builder = builder.body(request.body.clone());
    }
    let (started, clock) = (SystemTime::now(), Instant::now());
    let response = builder
        .send()
        .map_err(|e| t!("http.error.connection", error = cause(&e, url)).into_owned())?;
    let status = response.status();
    let version = format!("{:?}", response.version());
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            let value = value.to_str().map_or_else(
                |_| String::from_utf8_lossy(value.as_bytes()).into_owned(),
                str::to_owned,
            );
            (name.to_string(), value)
        })
        .collect();
    let head = |body: Vec<u8>| Response {
        version: version.clone(),
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().to_owned(),
        headers: headers.clone(),
        body,
        stored: None,
        elapsed_ms: clock.elapsed().as_millis(),
        started,
        sent_cookie: None,
    };
    if is_event_stream(status, &headers) {
        return Ok(Reply::Stream(Opened {
            head: head(Vec::new()),
            body: Box::new(response),
            session: None,
        }));
    }
    let limits = (body_file::MEMORY_LIMIT, body_file::SAVE_LIMIT);
    let (body, stored) = body_file::receive(response, spool, limits)
        .map_err(|e| t!("http.error.read", error = e).into_owned())?;
    let mut whole = head(body);
    whole.stored = Some(stored);
    Ok(Reply::Whole(whole))
}

/// The first of `path`, `path-1`, `path-2`... (suffix before the extension) that is free.
fn free_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    let extension = path.extension().map_or_else(String::new, |extension| {
        format!(".{}", extension.to_string_lossy())
    });
    (1..=u32::MAX)
        .map(|n| path.with_file_name(format!("{stem}-{n}{extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(path)
}

/// Writes the body to where `>>` or `>>!` points, relative to `directory`; the path written.
///
/// # Errors
///
/// Fails when the folder or the file cannot be written.
pub fn save_body(save: &Save, response: &Response, directory: &Path) -> Result<PathBuf, String> {
    let (target, overwrite) = match save {
        Save::Keep(path) => (path, false),
        Save::Overwrite(path) => (path, true),
    };
    let path = directory.join(target);
    let path = if overwrite { path } else { free_path(path) };
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match &response.stored {
            Some(stored) => fs::copy(&stored.path, &path).map(drop),
            None => fs::write(&path, &response.body),
        }
    };
    write().map_err(|e| t!("http.error.save", path = path.display(), error = e).into_owned())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};
    use std::net::TcpListener;

    /// Answers each connection with the next canned response and returns the requests it saw.
    fn serve(replies: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("an address").port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().expect("a connection");
                let mut buffer = [0_u8; 8192];
                let read = stream.read(&mut buffer).expect("a request");
                seen.push(String::from_utf8_lossy(&buffer[..read]).into_owned());
                stream.write_all(reply.as_bytes()).expect("a reply");
            }
            seen
        });
        (port, handle)
    }

    fn json_reply(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn request(port: u16, method: &str, path: &str) -> Request {
        Request {
            method: method.into(),
            url: format!("http://127.0.0.1:{port}{path}"),
            ..Request::default()
        }
    }

    #[test]
    fn sends_a_real_request_and_formats_json() {
        let (port, server) = serve(vec![json_reply("201 Created", "{\"ok\":true}")]);
        let mut sent = request(port, "POST", "/items");
        sent.headers = vec![("X-Neruvik".into(), "1".into())];
        sent.body = "{}".into();
        let response = send(&sent).unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("POST /items HTTP/1.1"), "{}", seen[0]);
        assert!(seen[0].to_ascii_lowercase().contains("x-neruvik: 1"));
        assert_eq!(
            (response.status, response.reason.as_str()),
            (201, "Created")
        );
        let shown = response.display();
        assert!(shown.starts_with("HTTP 201 Created"), "{shown}");
        assert!(shown.contains("\"ok\": true"), "{shown}");
        let bad = Request {
            url: "ftp://x".into(),
            ..sent
        };
        assert!(send(&bad).is_err());
    }

    /// A transport with an empty jar that is saved in a folder of its own, which goes
    /// when the returned handle is dropped.
    fn transport_with_jar() -> (Transport, Arc<Jar>, tempfile::TempDir) {
        let jar = Arc::new(Jar::default());
        let folder = tempfile::tempdir().expect("a temporary folder");
        let transport = Transport {
            jar: Some((Arc::clone(&jar), folder.path().join("cookies.json"))),
            ..Transport::default()
        };
        (transport, jar, folder)
    }

    #[test]
    fn a_received_cookie_goes_with_the_next_request_and_a_custom_one_is_merged() {
        let cookie = "HTTP/1.1 200 OK\r\nSet-Cookie: sid=abc; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let empty = json_reply("200 OK", "{}");
        let (port, server) = serve(vec![cookie.into(), empty.clone(), empty]);
        let (transport, jar, _folder) = transport_with_jar();
        send_with(&request(port, "POST", "/login"), &transport).unwrap();
        assert_eq!(jar.len(), 1);
        let response = send_with(&request(port, "GET", "/me"), &transport).unwrap();
        assert_eq!(response.sent_cookie.as_deref(), Some("sid=abc"));
        let mut custom = request(port, "GET", "/me");
        custom.headers = vec![("Cookie".into(), "theme=dark; sid=mine".into())];
        send_with(&custom, &transport).unwrap();
        let seen = server.join().unwrap();
        assert!(
            !seen[0].to_ascii_lowercase().contains("cookie:"),
            "{}",
            seen[0]
        );
        assert!(seen[1].contains("sid=abc"), "{}", seen[1]);
        assert!(seen[2].contains("theme=dark; sid=mine"), "{}", seen[2]);
        assert!(!seen[2].contains("sid=abc"), "{}", seen[2]);
    }

    #[test]
    fn no_cookie_jar_keeps_the_cookies_of_one_request_out() {
        let cookie = "HTTP/1.1 200 OK\r\nSet-Cookie: tracking=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (port, server) = serve(vec![cookie.into()]);
        let (transport, jar, _folder) = transport_with_jar();
        let mut sent = request(port, "GET", "/");
        sent.directives.no_cookie_jar = true;
        send_with(&sent, &transport).unwrap();
        server.join().unwrap();
        assert!(jar.is_empty());
    }

    #[test]
    fn a_cookie_set_by_a_redirect_is_kept() {
        let redirect = "HTTP/1.1 302 Found\r\nLocation: /home\r\nSet-Cookie: sid=hop\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (port, server) = serve(vec![redirect.into(), json_reply("200 OK", "{}")]);
        let (transport, jar, _folder) = transport_with_jar();
        send_with(&request(port, "POST", "/login"), &transport).unwrap();
        let seen = server.join().unwrap();
        assert!(seen[1].contains("sid=hop"), "{}", seen[1]);
        assert_eq!(jar.len(), 1);
    }

    #[test]
    fn a_multipart_upload_reaches_the_wire_with_its_boundary() {
        let (port, server) = serve(vec![json_reply("200 OK", "{}")]);
        let mut sent = request(port, "POST", "/upload");
        sent.headers = vec![(
            "Content-Type".into(),
            "multipart/form-data; boundary=B".into(),
        )];
        sent.body = b"--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.bin\"\r\n\r\n\x00\x01\r\n--B--\r\n".to_vec();
        send(&sent).unwrap();
        let seen = server.join().unwrap().remove(0);
        assert!(seen.contains("multipart/form-data; boundary=B"), "{seen}");
        assert!(seen.contains("filename=\"a.bin\""), "{seen}");
        assert!(seen.contains("content-length: 81"), "{seen}");
    }

    #[test]
    fn a_digest_challenge_is_answered_with_the_credentials() {
        let challenge = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"r\", nonce=\"n1\", qop=\"auth\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (port, server) = serve(vec![challenge.into(), json_reply("200 OK", "{}")]);
        let mut sent = request(port, "GET", "/secure?a=1");
        sent.digest = Some(("ada".into(), "pw".into()));
        let response = send(&sent).unwrap();
        let seen = server.join().unwrap();
        assert_eq!(response.status, 200);
        assert!(
            !seen[0].to_ascii_lowercase().contains("authorization"),
            "{}",
            seen[0]
        );
        assert!(seen[1].contains("Digest username=\"ada\""), "{}", seen[1]);
        assert!(seen[1].contains("uri=\"/secure?a=1\""), "{}", seen[1]);
    }

    #[test]
    fn the_query_method_and_a_basic_header_reach_the_wire() {
        let (port, server) = serve(vec![json_reply("200 OK", "[]")]);
        let mut sent = request(port, "QUERY", "/search");
        sent.headers = vec![("Authorization".into(), "Basic dXNlcjpwYXNz".into())];
        sent.body = "{\"q\":1}".into();
        send(&sent).unwrap();
        let seen = server.join().unwrap().remove(0);
        assert!(seen.starts_with("QUERY /search HTTP/1.1"), "{seen}");
        assert!(seen.contains("Basic dXNlcjpwYXNz"), "{seen}");
        assert!(seen.ends_with("{\"q\":1}"), "{seen}");
    }

    #[test]
    fn redirects_are_followed_unless_the_request_says_otherwise() {
        let redirect = "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (port, server) = serve(vec![redirect.into(), json_reply("200 OK", "{}")]);
        let followed = send(&request(port, "GET", "/start")).unwrap();
        assert_eq!(followed.status, 200);
        assert!(server.join().unwrap()[1].starts_with("GET /final"));

        let (port, server) = serve(vec![redirect.into()]);
        let mut stay = request(port, "GET", "/start");
        stay.directives.no_redirect = true;
        let response = send(&stay).unwrap();
        server.join().unwrap();
        assert_eq!(response.status, 302);
        assert_eq!(response.header("location"), Some("/final"));
    }

    #[test]
    fn responses_are_saved_with_a_suffix_or_overwritten() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut response = Response {
            version: "HTTP/1.1".into(),
            status: 200,
            reason: "OK".into(),
            headers: Vec::new(),
            body: b"one".to_vec(),
            stored: None,
            elapsed_ms: 1,
            started: SystemTime::now(),
            sent_cookie: None,
        };
        let first = save_body(&Save::Keep("out/r.json".into()), &response, dir.path())
            .map_err(io::Error::other)?;
        response.body = b"two".to_vec();
        let second = save_body(&Save::Keep("out/r.json".into()), &response, dir.path())
            .map_err(io::Error::other)?;
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("r-1.json")
        );
        assert_eq!(fs::read(&first)?, b"one");
        response.body = b"three".to_vec();
        save_body(&Save::Overwrite("out/r.json".into()), &response, dir.path())
            .map_err(io::Error::other)?;
        assert_eq!(fs::read(&first)?, b"three");
        assert_eq!(fs::read(&second)?, b"two");
        Ok(())
    }

    #[test]
    fn a_token_captured_from_a_real_response_is_used_by_the_next_request() {
        use crate::http::{
            Scope,
            env::{Environment, Source, Value},
            request_at,
            scope::Captured,
        };
        let (port, server) = serve(vec![
            json_reply("200 OK", "{\"data\": {\"token\": \"tok-123\"}}"),
            json_reply("200 OK", "{}"),
        ]);
        let text = format!(
            "@host = http://127.0.0.1:{port}\n\n### Login\n# @capture token = body.$.data.token\nPOST {{{{host}}}}/login\n\n### Me\nGET {{{{host}}}}/me\nAuthorization: Bearer {{{{token}}}}\n"
        );
        let environment = Environment::default();
        let mut captured = Captured::new();
        let scope = Scope::new(&text, &captured, &environment);
        // Before the login there is no token.
        assert!(request_at(&text, 7, &scope, Path::new(".")).is_err());
        let (_, login) = request_at(&text, 3, &scope, Path::new(".")).unwrap();
        let response = send(&login).unwrap();
        for capture in &login.captures {
            captured.insert(
                capture.name.clone(),
                Value {
                    text: capture.extract(&response).unwrap(),
                    source: Source::Captured("Login".into()),
                },
            );
        }
        let scope = Scope::new(&text, &captured, &environment);
        let (_, me) = request_at(&text, 7, &scope, Path::new(".")).unwrap();
        assert_eq!(me.masked, ["tok-123"]);
        send(&me).unwrap();
        let seen = server.join().unwrap();
        assert!(seen[1].contains("Bearer tok-123"), "{}", seen[1]);
    }

    fn reply_with(kind: &str, body: &[u8]) -> Vec<u8> {
        let mut reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        reply.extend_from_slice(body);
        reply
    }

    /// Serves one canned response of raw bytes.
    fn serve_bytes(reply: Vec<u8>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("an address").port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("a connection");
            let mut buffer = [0_u8; 8192];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(&reply);
        });
        port
    }

    #[test]
    fn a_body_of_several_megabytes_is_saved_whole_and_only_its_start_is_kept_in_memory() {
        let spool = tempfile::tempdir().expect("a folder");
        let line = "{\"id\": 1, \"name\": \"alpha\"},\n";
        let body: String = line.repeat(8_400_000 / line.len());
        let port = serve_bytes(reply_with("application/json", body.as_bytes()));
        let transport = Transport {
            spool: Some(spool.path().to_path_buf()),
            ..Transport::default()
        };
        let response = send_with(&request(port, "GET", "/big"), &transport).expect("a response");
        let stored = response.stored.as_ref().expect("a stored body");
        assert_eq!(stored.size, body.len() as u64);
        assert!(!stored.limit_hit);
        assert_eq!(response.size(), body.len() as u64);
        assert!(response.is_partial());
        assert_eq!(response.body.len(), body_file::MEMORY_LIMIT);
        assert_eq!(fs::read(&stored.path).expect("the file"), body.as_bytes());
        // The view gets only the start of it, in whole lines.
        let shown = response.shown_text();
        assert!(
            shown.len() <= body_file::PREVIEW_LIMIT && shown.ends_with("},"),
            "{}",
            shown.len()
        );
        assert!(
            response.display().contains("8.0 MB"),
            "{}",
            response.display().lines().next().unwrap_or_default()
        );
    }

    #[test]
    fn an_image_has_no_text_in_the_view_and_a_file_of_its_own() {
        let spool = tempfile::tempdir().expect("a folder");
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("a png");
        let port = serve_bytes(reply_with("image/png", &png));
        let transport = Transport {
            spool: Some(spool.path().to_path_buf()),
            ..Transport::default()
        };
        let response =
            send_with(&request(port, "GET", "/logo.png"), &transport).expect("a response");
        assert_eq!(response.kind(), body_file::Kind::Image);
        assert_eq!(response.shown_text(), "");
        assert_eq!(response.size(), png.len() as u64);
        let stored = response.stored.expect("a stored body");
        assert_eq!(fs::read(stored.path).expect("the file"), png);
    }

    #[test]
    fn the_body_goes_where_save_points_as_well() {
        let spool = tempfile::tempdir().expect("a folder");
        let out = tempfile::tempdir().expect("a folder");
        let port = serve_bytes(reply_with("application/json", b"{\"a\":1}"));
        let transport = Transport {
            spool: Some(spool.path().to_path_buf()),
            ..Transport::default()
        };
        let response = send_with(&request(port, "GET", "/a"), &transport).expect("a response");
        let path =
            save_body(&Save::Keep("out/a.json".into()), &response, out.path()).expect("saved");
        assert_eq!(fs::read(path).expect("the file"), b"{\"a\":1}");
        // The spool file is still there for the history.
        assert!(response.stored.is_some_and(|stored| stored.path.exists()));
    }
}
