//! The request history, saved as HAR 1.2 files so other tools can read it too.

use super::{
    body_file, clock, history,
    send::Response,
    syntax::{Protocol, Request},
    websocket::{Close, Kind, Message, Transcript},
};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Where the history of a project lives, below its data folder.
pub const HISTORY_DIR: &str = "http/history";

fn pairs(items: &[(String, String)]) -> Vec<Value> {
    items
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect()
}

/// The cookies of a `Cookie` header, as HAR `cookies`.
fn request_cookies(header: Option<&str>) -> Vec<Value> {
    header
        .into_iter()
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| json!({"name": name.trim(), "value": value.trim()}))
        .collect()
}

/// The cookies of the `Set-Cookie` headers, as HAR `cookies`.
fn response_cookies(headers: &[(String, String)]) -> Vec<Value> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| {
            let mut parts = value.split(';');
            let (name, text) = parts.next()?.split_once('=')?;
            let mut cookie = json!({"name": name.trim(), "value": text.trim()});
            for attribute in parts {
                let (key, text) = attribute.split_once('=').unwrap_or((attribute, ""));
                match key.trim().to_ascii_lowercase().as_str() {
                    "path" => cookie["path"] = json!(text.trim()),
                    "domain" => cookie["domain"] = json!(text.trim()),
                    "expires" => cookie["expires"] = json!(text.trim()),
                    "httponly" => cookie["httpOnly"] = json!(true),
                    "secure" => cookie["secure"] = json!(true),
                    _ => {}
                }
            }
            Some(cookie)
        })
        .collect()
}

/// Where the request was written, in the `_neruvik` field of the HAR entry. Other HAR tools
/// ignore custom fields that start with an underscore.
fn origin_field(request: &Request) -> Value {
    let origin = &request.origin;
    let mut field = json!({
        "file": origin.file,
        "line": origin.line,
        "name": origin.name,
        "environment": origin.environment,
        "kind": request.protocol.name(),
    });
    if !origin.template.is_empty() {
        field["template"] = json!(origin.template);
    }
    field
}

/// The HAR document for one exchange.
pub fn document(request: &Request, response: &Response) -> Value {
    let query: Vec<(String, String)> = url::Url::parse(&request.url).map_or_else(
        |_| Vec::new(),
        |url| {
            url.query_pairs()
                .map(|(name, value)| (name.into_owned(), value.into_owned()))
                .collect()
        },
    );
    let mut har_request = json!({
        "method": request.method,
        "url": request.url,
        "httpVersion": "HTTP/1.1",
        "cookies": request_cookies(response.sent_cookie.as_deref()),
        "headers": pairs(&request.headers),
        "queryString": pairs(&query),
        "headersSize": -1,
        "bodySize": request.body.len(),
    });
    if !request.body.is_empty() {
        let mime = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, value)| value.as_str());
        har_request["postData"] = json!({"mimeType": mime, "text": request.body_text()});
    }
    let mime = response.header("content-type").unwrap_or_default();
    // A body read from the network is a file of its own; only a small text is also kept here,
    // so that other HAR tools can read the entry. What was built in memory has no file.
    let mut content = json!({"size": response.size(), "mimeType": mime});
    let small_text = response.kind() == body_file::Kind::Text
        && response.size() <= body_file::HAR_TEXT_LIMIT
        && !response.is_partial();
    if response.stored.is_none() || small_text {
        content["text"] = json!(response.text());
    }
    json!({"log": {
        "version": "1.2",
        "creator": {"name": "Neruvik", "version": env!("CARGO_PKG_VERSION")},
        "entries": [{
            "startedDateTime": clock::iso8601(response.started),
            "time": response.elapsed_ms,
            "request": har_request,
            "response": {
                "status": response.status,
                "statusText": response.reason,
                "httpVersion": response.version,
                "cookies": response_cookies(&response.headers),
                "headers": pairs(&response.headers),
                "content": content,
                "redirectURL": response.header("location").unwrap_or_default(),
                "headersSize": -1,
                "bodySize": response.size(),
            },
            "cache": {},
            "timings": {"send": 0, "wait": response.elapsed_ms, "receive": 0},
            "_neruvik": origin_field(request),
        }],
    }})
}

/// What a followed event stream adds to its entry, in the `_neruvik` field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamFacts {
    /// How many events arrived.
    pub events: usize,
    /// How long the stream lasted after its headers, in milliseconds.
    pub duration_ms: u128,
    /// How many of the oldest lines the entry does not hold, because the stream was longer than
    /// the history keeps.
    pub dropped_lines: usize,
}

/// How much of the history is kept: the newest exchanges within a count and a total size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    /// The most exchanges kept; the oldest ones go first.
    pub entries: usize,
    /// The most bytes all the exchanges take together; 0 for no limit. The newest exchange
    /// stays whatever its size.
    pub bytes: u64,
}

impl Retention {
    #[cfg(test)]
    pub const fn entries(entries: usize) -> Self {
        Self { entries, bytes: 0 }
    }
}

/// What replaces a private value in the history.
pub const MASK: &str = "***";

/// The shortest private value that is masked: shorter ones would also hide parts of
/// ordinary words and numbers.
const MIN_MASKED: usize = 4;

/// Replaces `secrets` in every string of `value`.
fn mask(value: &mut Value, secrets: &[&str]) {
    match value {
        Value::String(text) => {
            if secrets.iter().any(|secret| text.contains(secret)) {
                *text = mask_text(text, secrets);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| mask(item, secrets)),
        Value::Object(entries) => entries.values_mut().for_each(|item| mask(item, secrets)),
        _ => {}
    }
}

/// `text` with every one of `secrets` replaced by [`MASK`].
pub(super) fn mask_text(text: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .fold(text.to_owned(), |text, secret| text.replace(secret, MASK))
}

/// The private values to hide, the longest first, so that a value which contains another is
/// hidden whole.
pub(super) fn secrets_of<'a>(request: &'a Request, also: &'a [String]) -> Vec<&'a str> {
    let mut secrets: Vec<&str> = request
        .masked
        .iter()
        .chain(also)
        .map(String::as_str)
        .filter(|secret| secret.len() >= MIN_MASKED)
        .collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    secrets
}

/// The HAR document with the values of `request.masked` and `also` (what the response
/// handed over) replaced by [`MASK`], so that the history holds no private value.
pub fn masked_document(request: &Request, response: &Response, also: &[String]) -> Value {
    let secrets = secrets_of(request, also);
    let mut document = document(request, response);
    mask(&mut document, &secrets);
    document
}

/// Writes the exchange as a new `.har` file in `history`, named by its time and method.
/// Private values, and the values in `also`, are replaced by [`MASK`]. The history keeps at
/// most `limit` files: the oldest ones are removed.
///
/// # Errors
///
/// Fails when the folder or the file cannot be written.
pub fn save(
    history: &Path,
    request: &Request,
    response: &Response,
    also: &[String],
    limit: Retention,
) -> io::Result<PathBuf> {
    let mut document = masked_document(request, response, also);
    let body = body_of(request, response, also);
    write(
        history,
        response.started,
        stem_of(request),
        &mut document,
        (body, limit),
    )
}

/// What goes into the file of the body of an exchange.
enum Body<'a> {
    /// The streamed file, moved into place as it is.
    Stored(&'a body_file::Stored, &'static str),
    /// A body that is small enough to be held in memory, with its private values replaced.
    Masked(Vec<u8>, &'static str),
}

fn body_of<'a>(request: &Request, response: &'a Response, also: &[String]) -> Option<Body<'a>> {
    let extension = body_file::extension(response.header("content-type"));
    let stored = response.stored.as_ref()?;
    let secrets = secrets_of(request, also);
    if response.kind() == body_file::Kind::Text && !response.is_partial() && !secrets.is_empty() {
        let masked = mask_bytes(&response.body, &secrets);
        if masked != response.body {
            return Some(Body::Masked(masked, extension));
        }
    }
    Some(Body::Stored(stored, extension))
}

/// Writes a followed event stream as one entry: `response.content.text` holds the lines
/// received, `_neruvik.kind` is `sse`, and the event count and the duration are in `_neruvik`.
/// Private values are replaced as in [`save`].
///
/// # Errors
///
/// Fails when the folder or the file cannot be written.
pub fn save_stream(
    history: &Path,
    request: &Request,
    response: &Response,
    facts: StreamFacts,
    also: &[String],
    limit: Retention,
) -> io::Result<PathBuf> {
    let mut document = masked_document(request, response, also);
    let entry = &mut document["log"]["entries"][0]["_neruvik"];
    entry["events"] = json!(facts.events);
    entry["durationMs"] = json!(facts.duration_ms);
    if facts.dropped_lines > 0 {
        entry["droppedLines"] = json!(facts.dropped_lines);
    }
    write(
        history,
        response.started,
        stem_of(request),
        &mut document,
        (None, limit),
    )
}

/// What a WebSocket session adds to its entry, in the `_neruvik` field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SocketFacts {
    /// How many text and binary messages were sent and received.
    pub messages: usize,
    /// How long the connection lasted, in milliseconds.
    pub duration_ms: u128,
    /// How the session closed.
    pub close: Option<Close>,
    /// How many of the oldest messages the entry does not hold.
    pub dropped: usize,
    /// How many payloads were cut to fit.
    pub truncated: usize,
}

/// The bytes of `data` with every secret in them replaced by [`MASK`].
fn mask_bytes(data: &[u8], secrets: &[&str]) -> Vec<u8> {
    let mut data = data.to_vec();
    for secret in secrets {
        let secret = secret.as_bytes();
        let mut at = 0;
        while at + secret.len() <= data.len() {
            if data[at..].starts_with(secret) {
                data.splice(at..at + secret.len(), MASK.bytes());
                at += MASK.len();
            } else {
                at += 1;
            }
        }
    }
    data
}

/// A message of a session as Chrome's `_webSocketMessages` writes it: its direction, the time
/// in seconds since 1970, the opcode, and the data, which is base64 unless the frame is text.
fn message_json(message: &Message, secrets: &[&str]) -> Value {
    let data = if message.kind == Kind::Text {
        message.har_data()
    } else {
        Message {
            data: mask_bytes(&message.data, secrets),
            ..message.clone()
        }
        .har_data()
    };
    let time = message
        .at
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());
    json!({
        "type": message.direction.name(),
        "time": time,
        "opcode": message.kind.opcode(),
        "data": data,
    })
}

/// Writes a WebSocket session as one entry: the handshake as the request and the response
/// (status 101), the messages in `_webSocketMessages`, and what the session adds in
/// `_neruvik` (`kind`, `messages`, `durationMs`, how it closed). Private values are replaced
/// by [`MASK`] in the headers, the body and every message, the messages included after they
/// were added, so that a secret the server sent back is hidden too.
///
/// # Errors
///
/// Fails when the folder or the file cannot be written.
pub fn save_websocket(
    history: &Path,
    request: &Request,
    response: &Response,
    transcript: &Transcript,
    facts: &SocketFacts,
    limit: Retention,
) -> io::Result<PathBuf> {
    let secrets = secrets_of(request, &[]);
    let mut document = document(request, response);
    let entry = &mut document["log"]["entries"][0];
    entry["_webSocketMessages"] = Value::Array(
        transcript
            .messages()
            .map(|message| message_json(message, &secrets))
            .collect(),
    );
    entry["time"] = json!(response.elapsed_ms + facts.duration_ms);
    let neruvik = &mut entry["_neruvik"];
    neruvik["messages"] = json!(facts.messages);
    neruvik["durationMs"] = json!(facts.duration_ms);
    if let Some(close) = &facts.close {
        neruvik["closeCode"] = json!(close.code);
        neruvik["closeReason"] = json!(close.reason);
        neruvik["closedBy"] = json!(if close.by_server { "server" } else { "client" });
    }
    if facts.dropped > 0 {
        neruvik["droppedMessages"] = json!(facts.dropped);
    }
    if facts.truncated > 0 {
        neruvik["truncatedMessages"] = json!(facts.truncated);
    }
    mask(&mut document, &secrets);
    write(
        history,
        response.started,
        stem_of(request),
        &mut document,
        (None, limit),
    )
}

/// What names a history file besides its time: the method, or `websocket` for a session.
fn stem_of(request: &Request) -> &str {
    if request.protocol == Protocol::WebSocket {
        "websocket"
    } else {
        &request.method
    }
}

/// Writes a request that got no response, with status 0 and the error in `_error`, so that
/// the history shows what failed.
///
/// # Errors
///
/// Fails when the folder or the file cannot be written.
pub fn save_failure(
    history: &Path,
    request: &Request,
    error: &str,
    limit: Retention,
) -> io::Result<PathBuf> {
    let started = SystemTime::now();
    let response = Response {
        version: "HTTP/1.1".into(),
        status: 0,
        reason: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
        stored: None,
        elapsed_ms: 0,
        started,
        sent_cookie: None,
    };
    let mut document = masked_document(request, &response, &[]);
    let secrets = secrets_of(request, &[]);
    let mut message = Value::String(error.to_owned());
    mask(&mut message, &secrets);
    document["log"]["entries"][0]["_error"] = message;
    write(
        history,
        started,
        stem_of(request),
        &mut document,
        (None, limit),
    )
}

/// The name of the HAR file in the folder of an exchange.
pub const EXCHANGE_FILE: &str = "exchange.har";

/// The name of the request, as a `.http` file, in the folder of an exchange.
pub const REQUEST_FILE: &str = "request.http";

fn write(
    history: &Path,
    started: SystemTime,
    name: &str,
    document: &mut Value,
    (body, limit): (Option<Body<'_>>, Retention),
) -> io::Result<PathBuf> {
    fs::create_dir_all(history)?;
    let stem = format!(
        "{}-{}",
        clock::file_stamp(started),
        name.to_ascii_lowercase()
    );
    let mut folder = history.join(&stem);
    for n in 1.. {
        if !folder.exists() && !history.join(format!("{stem}.har")).exists() {
            break;
        }
        folder = history.join(format!("{stem}-{n}"));
    }
    fs::create_dir_all(&folder)?;
    let written = write_entry(&folder, document, body);
    if written.is_err() {
        let _ = fs::remove_dir_all(&folder);
    }
    let path = written?;
    prune(history, limit);
    Ok(path)
}

fn write_entry(folder: &Path, document: &mut Value, body: Option<Body<'_>>) -> io::Result<PathBuf> {
    let file = match body {
        Some(Body::Stored(stored, extension)) => Some(body_file::place(stored, folder, extension)?),
        Some(Body::Masked(data, extension)) => {
            let path = folder.join(format!("{}.{extension}", body_file::STEM));
            fs::write(&path, data)?;
            Some(path)
        }
        None => None,
    };
    if let Some(name) = file.as_ref().and_then(|path| path.file_name()) {
        document["log"]["entries"][0]["response"]["content"]["_file"] =
            json!(name.to_string_lossy());
    }
    let path = folder.join(EXCHANGE_FILE);
    fs::write(&path, serde_json::to_string_pretty(document)?)?;
    // The request next to the exchange, as the `.http` file that sends it again; it is made from
    // the masked document, so it holds no private value either.
    if let Some(detail) = history::read(&path) {
        fs::write(folder.join(REQUEST_FILE), detail.to_http())?;
    }
    Ok(path)
}

/// What an exchange is made of on disk: its folder, or a `.har` file of an older version or
/// another tool.
fn entry_root(har: &Path) -> PathBuf {
    if har.file_name().is_some_and(|name| name == EXCHANGE_FILE) {
        har.parent()
            .map_or_else(|| har.to_path_buf(), Path::to_path_buf)
    } else {
        har.to_path_buf()
    }
}

/// The `.har` files of `history`, the oldest first: `<time>-<method>/exchange.har`, and the
/// flat `.har` files that older versions and other tools write.
pub fn files(history: &Path) -> Vec<PathBuf> {
    let mut files: Vec<(String, PathBuf)> = fs::read_dir(history)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                let har = path.join(EXCHANGE_FILE);
                har.is_file().then_some((name, har))
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("har"))
            {
                let key = name.strip_suffix(".har").unwrap_or(&name).to_owned();
                Some((key, path))
            } else {
                None
            }
        })
        .collect();
    files.sort();
    files.into_iter().map(|(_, path)| path).collect()
}

/// How many bytes a file or a folder takes.
fn size_of(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| size_of(&entry.path()))
            .sum()
    } else {
        meta.len()
    }
}

/// Removes an exchange with everything that belongs to it.
pub fn remove(har: &Path) -> io::Result<()> {
    let root = entry_root(har);
    if root.is_dir() {
        fs::remove_dir_all(root)
    } else {
        fs::remove_file(root)
    }
}

/// The file that holds the body of the exchange of `har`, when it has one.
pub fn body_path(har: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(har).ok()?;
    let document: Value = serde_json::from_str(&text).ok()?;
    let name = document["log"]["entries"][0]["response"]["content"]["_file"].as_str()?;
    // Only a file in the folder of the exchange: a HAR file of another tool can say anything.
    let name = Path::new(name);
    let plain = name.components().count() == 1
        && name
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
    let path = har.parent()?.join(name);
    (plain && path.is_file()).then_some(path)
}

/// Removes the oldest exchanges so that no more than `limit.entries` are left, and, when
/// `limit.bytes` is set, so that they take no more than that together. The newest one stays.
pub fn prune(history: &Path, limit: Retention) {
    let files = files(history);
    let excess = files.len().saturating_sub(limit.entries.max(1));
    let mut kept = files.len() - excess;
    // A file that cannot be removed stays in the history.
    for old in files.iter().take(excess) {
        let _ = remove(old);
    }
    if limit.bytes == 0 {
        return;
    }
    let rest = &files[excess..];
    let mut total: u64 = rest.iter().map(|har| size_of(&entry_root(har))).sum();
    for old in rest {
        if total <= limit.bytes || kept <= 1 {
            break;
        }
        let size = size_of(&entry_root(old));
        if remove(old).is_ok() {
            total = total.saturating_sub(size);
            kept -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use std::time::SystemTime;

    fn exchange() -> (Request, Response) {
        let request = Request {
            method: "POST".into(),
            url: "http://a.test/items?limit=2&tag=x".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: "{\"a\":1}".into(),
            ..Request::default()
        };
        let response = Response {
            version: "HTTP/1.1".into(),
            status: 201,
            reason: "Created".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: b"{\"ok\":true}".to_vec(),
            stored: None,
            elapsed_ms: 12,
            started: SystemTime::now(),
            sent_cookie: None,
        };
        (request, response)
    }

    #[test]
    fn the_document_has_the_fields_a_har_reader_needs() {
        let (request, response) = exchange();
        let har = document(&request, &response);
        let entry = &har["log"]["entries"][0];
        assert_eq!(har["log"]["version"], "1.2");
        assert_eq!(har["log"]["creator"]["name"], "Neruvik");
        assert_eq!(entry["request"]["method"], "POST");
        assert_eq!(entry["request"]["queryString"][1]["name"], "tag");
        assert_eq!(entry["request"]["postData"]["text"], "{\"a\":1}");
        assert_eq!(entry["response"]["status"], 201);
        assert_eq!(entry["response"]["content"]["text"], "{\"ok\":true}");
        assert!(
            entry["startedDateTime"]
                .as_str()
                .is_some_and(|s| s.ends_with('Z'))
        );
        assert_eq!(entry["time"], 12);
    }

    #[test]
    fn private_values_never_reach_the_history() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut request, mut response) = exchange();
        request.url = "http://a.test/items?key=hunter22".into();
        request
            .headers
            .push(("Authorization".into(), "Bearer hunter22".into()));
        request.body = "{\"password\":\"hunter22\",\"id\":42}".into();
        request.masked = vec!["hunter22".into(), "42".into()];
        response.body = b"{\"token\":\"fresh-token\",\"you\":\"hunter22\"}".to_vec();
        let path = save(
            dir.path(),
            &request,
            &response,
            &["fresh-token".to_owned()],
            Retention::entries(200),
        )?;
        let text = fs::read_to_string(path)?;
        assert!(!text.contains("hunter22"), "{text}");
        assert!(!text.contains("fresh-token"), "{text}");
        assert!(text.contains("Bearer ***"), "{text}");
        assert!(text.contains("\\\"id\\\":42"), "short values stay: {text}");
        Ok(())
    }

    #[test]
    fn a_stream_is_one_entry_with_its_lines_its_kind_and_its_facts() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut request, mut response) = exchange();
        request.protocol = crate::http::Protocol::Sse;
        request.masked = vec!["hunter22".into()];
        response.body = b"event: login\ndata: {\"token\": \"hunter22\"}\nid: 1\n\n".to_vec();
        response.headers = vec![("Content-Type".into(), "text/event-stream".into())];
        let facts = StreamFacts {
            events: 1,
            duration_ms: 18_000,
            dropped_lines: 3,
        };
        let path = save_stream(
            dir.path(),
            &request,
            &response,
            facts,
            &[],
            Retention::entries(200),
        )?;
        let text = fs::read_to_string(path)?;
        assert!(!text.contains("hunter22"), "{text}");
        let parsed: Value = serde_json::from_str(&text)?;
        let entry = &parsed["log"]["entries"][0];
        assert_eq!(entry["_neruvik"]["kind"], "sse");
        assert_eq!(entry["_neruvik"]["events"], 1);
        assert_eq!(entry["_neruvik"]["durationMs"], 18_000);
        assert_eq!(entry["_neruvik"]["droppedLines"], 3);
        let lines = entry["response"]["content"]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(
            lines.starts_with("event: login\ndata: {\"token\": \"***\"}"),
            "{lines}"
        );
        Ok(())
    }

    #[test]
    fn each_exchange_gets_its_own_file() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let history = dir.path().join("http/history");
        let (request, response) = exchange();
        let first = save(&history, &request, &response, &[], Retention::entries(200))?;
        let second = save(&history, &request, &response, &[], Retention::entries(200))?;
        assert_ne!(first, second);
        assert_eq!(first.extension().and_then(|e| e.to_str()), Some("har"));
        let text = fs::read_to_string(&second)?;
        let parsed: Value = serde_json::from_str(&text)?;
        assert_eq!(parsed["log"]["entries"][0]["response"]["status"], 201);
        Ok(())
    }

    #[test]
    fn a_websocket_session_is_one_entry_and_a_secret_is_hidden_in_every_message() -> io::Result<()>
    {
        use crate::http::websocket::{Direction, Kind, Message};
        let dir = tempfile::tempdir()?;
        let (mut request, mut response) = exchange();
        request.protocol = crate::http::Protocol::WebSocket;
        request.method = "GET".into();
        request.url = "ws://a.test/chat".into();
        request.masked = vec!["hunter22".into()];
        response.status = 101;
        response.reason = "Switching Protocols".into();
        response.body = Vec::new();
        let mut transcript = Transcript::default();
        transcript.push(Message::new(
            Direction::Sent,
            Kind::Text,
            b"{\"password\":\"hunter22\"}".to_vec(),
        ));
        // The server sends the secret back, as text and inside a binary frame.
        transcript.push(Message::new(
            Direction::Received,
            Kind::Text,
            b"you are hunter22".to_vec(),
        ));
        transcript.push(Message::new(
            Direction::Received,
            Kind::Binary,
            [&[0_u8, 1][..], b"hunter22", &[255]].concat(),
        ));
        let facts = SocketFacts {
            messages: 3,
            duration_ms: 42_000,
            close: Some(Close {
                by_server: true,
                code: 1001,
                reason: "going away".into(),
            }),
            dropped: 0,
            truncated: 0,
        };
        let path = save_websocket(
            dir.path(),
            &request,
            &response,
            &transcript,
            &facts,
            Retention::entries(200),
        )?;
        assert!(
            path.parent()
                .is_some_and(|folder| folder.to_string_lossy().ends_with("-websocket")),
            "{path:?}"
        );
        let text = fs::read_to_string(&path)?;
        assert!(!text.contains("hunter22"), "{text}");
        let parsed: Value = serde_json::from_str(&text)?;
        let entry = &parsed["log"]["entries"][0];
        assert_eq!(entry["response"]["status"], 101);
        assert_eq!(entry["_neruvik"]["kind"], "websocket");
        assert_eq!(entry["_neruvik"]["messages"], 3);
        assert_eq!(entry["_neruvik"]["durationMs"], 42_000);
        assert_eq!(entry["_neruvik"]["closeCode"], 1001);
        assert_eq!(entry["_neruvik"]["closedBy"], "server");
        let messages = entry["_webSocketMessages"].as_array().expect("messages");
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["type"], "send");
        assert_eq!(messages[0]["data"], "{\"password\":\"***\"}");
        assert_eq!(messages[1]["data"], "you are ***");
        // Chrome writes the time in seconds and a binary frame as base64.
        assert!(
            messages[0]["time"]
                .as_f64()
                .is_some_and(|time| time > 1.0e9)
        );
        assert_eq!(
            (messages[2]["opcode"].as_u64(), messages[2]["type"].as_str()),
            (Some(2), Some("receive"))
        );
        let data = messages[2]["data"].as_str().unwrap_or_default();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .expect("base64");
        assert_eq!(bytes, [&[0_u8, 1][..], b"***", &[255]].concat());
        Ok(())
    }

    /// A response whose body was streamed to a file, as `send` hands it back.
    fn streamed(
        spool: &Path,
        content_type: &str,
        data: &[u8],
        memory: usize,
    ) -> io::Result<Response> {
        let (_, mut response) = exchange();
        response
            .headers
            .retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
        response
            .headers
            .push(("Content-Type".into(), content_type.into()));
        let (head, stored) = body_file::receive(data, spool, (memory, 1 << 30))?;
        response.body = head;
        response.stored = Some(stored);
        Ok(response)
    }

    #[test]
    fn an_exchange_is_a_folder_with_the_request_the_har_file_and_the_body() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let history = dir.path().join("http/history");
        let (request, _) = exchange();
        let response = streamed(
            &dir.path().join("spool"),
            "application/json",
            b"{\"a\": 1}",
            1024,
        )?;
        let path = save(&history, &request, &response, &[], Retention::entries(10))?;
        let folder = path.parent().expect("a folder");
        assert!(
            folder
                .file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with("-post"))
        );
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some(EXCHANGE_FILE)
        );
        assert_eq!(fs::read(folder.join("response.json"))?, b"{\"a\": 1}");
        assert!(folder.join(REQUEST_FILE).is_file());
        let har: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        let content = &har["log"]["entries"][0]["response"]["content"];
        assert_eq!(content["_file"], "response.json");
        assert_eq!(content["size"], 8);
        assert_eq!(content["mimeType"], "application/json");
        assert_eq!(content["text"], "{\"a\": 1}");
        assert_eq!(body_path(&path), Some(folder.join("response.json")));
        Ok(())
    }

    #[test]
    fn a_large_or_binary_body_is_only_referenced_from_the_har_file() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let history = dir.path().join("history");
        let spool = dir.path().join("spool");
        let (request, _) = exchange();
        let big = vec![b'x'; 300 * 1024];
        let png = [0x89, b'P', b'N', b'G', 0, 1, 2, 3];
        for (kind, data, name) in [
            ("text/plain", big.as_slice(), "response.txt"),
            ("image/png", png.as_slice(), "response.png"),
            ("application/x-thing", png.as_slice(), "response.bin"),
        ] {
            let response = streamed(&spool, kind, data, 1 << 20)?;
            let path = save(&history, &request, &response, &[], Retention::entries(10))?;
            let har: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
            let content = &har["log"]["entries"][0]["response"]["content"];
            assert!(content.get("text").is_none(), "{kind}");
            assert_eq!(content["_file"], name);
            assert_eq!(content["size"], data.len());
            assert_eq!(fs::read(path.with_file_name(name))?, data);
        }
        Ok(())
    }

    #[test]
    fn a_secret_is_masked_in_the_body_file_of_a_small_text() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut request, _) = exchange();
        request.masked = vec!["hunter22".into()];
        let response = streamed(
            &dir.path().join("spool"),
            "application/json",
            b"{\"you\":\"hunter22\"}",
            1024,
        )?;
        let path = save(
            &dir.path().join("h"),
            &request,
            &response,
            &[],
            Retention::entries(10),
        )?;
        let body = fs::read_to_string(path.with_file_name("response.json"))?;
        assert_eq!(body, "{\"you\":\"***\"}");
        Ok(())
    }

    #[test]
    fn the_limits_remove_the_oldest_folders_with_their_files() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let history = dir.path().join("history");
        let spool = dir.path().join("spool");
        let (request, _) = exchange();
        let mut paths = Vec::new();
        for n in 0..4_u64 {
            let mut response = streamed(&spool, "text/plain", &vec![b'a'; 10_000], 100)?;
            response.started = UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000 + n);
            paths.push(save(
                &history,
                &request,
                &response,
                &[],
                Retention::entries(100),
            )?);
        }
        assert_eq!(files(&history).len(), 4);
        prune(&history, Retention::entries(3));
        assert!(!paths[0].exists() && !paths[0].parent().expect("a folder").exists());
        assert_eq!(files(&history).len(), 3);
        // Two exchanges of about 10 KB fit in 25 KB; the newest always stays.
        prune(
            &history,
            Retention {
                entries: 100,
                bytes: 25_000,
            },
        );
        assert_eq!(files(&history), paths[2..].to_vec());
        prune(
            &history,
            Retention {
                entries: 100,
                bytes: 1,
            },
        );
        assert_eq!(files(&history), paths[3..].to_vec());
        assert_eq!(history::clear(&history), 1);
        assert_eq!(files(&history).len(), 0);
        Ok(())
    }

    #[test]
    fn a_flat_har_file_of_another_tool_is_still_read_and_pruned() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (request, response) = exchange();
        let document = document(&request, &response);
        fs::write(
            dir.path().join("20200101-000000-get.har"),
            document.to_string(),
        )?;
        let path = save(dir.path(), &request, &response, &[], Retention::entries(10))?;
        assert_eq!(files(dir.path()).len(), 2);
        assert!(history::read(&files(dir.path())[0]).is_some());
        prune(dir.path(), Retention::entries(1));
        assert_eq!(files(dir.path()), vec![path]);
        Ok(())
    }

    #[test]
    fn a_body_file_outside_the_folder_of_the_exchange_is_not_followed() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("secret.txt"), "x")?;
        let har = dir.path().join("sub").join(EXCHANGE_FILE);
        fs::create_dir_all(har.parent().expect("a folder"))?;
        let document =
            json!({"log": {"entries": [{"response": {"content": {"_file": "../secret.txt"}}}]}});
        fs::write(&har, document.to_string())?;
        assert_eq!(body_path(&har), None);
        Ok(())
    }
}
