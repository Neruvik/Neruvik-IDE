//! The request history, saved as HAR 1.2 files so other tools can read it too.

use super::{
    clock,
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
    json!({
        "file": origin.file,
        "line": origin.line,
        "name": origin.name,
        "environment": origin.environment,
        "kind": request.protocol.name(),
    })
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
                "content": {"size": response.body.len(), "mimeType": mime, "text": response.text()},
                "redirectURL": response.header("location").unwrap_or_default(),
                "headersSize": -1,
                "bodySize": response.body.len(),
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

/// What replaces a private value in the history.
pub const MASK: &str = "***";

/// The shortest private value that is masked: shorter ones would also hide parts of
/// ordinary words and numbers.
const MIN_MASKED: usize = 4;

/// Replaces `secrets` in every string of `value`.
fn mask(value: &mut Value, secrets: &[&str]) {
    match value {
        Value::String(text) => {
            for secret in secrets {
                if text.contains(secret) {
                    *text = text.replace(secret, MASK);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| mask(item, secrets)),
        Value::Object(entries) => entries.values_mut().for_each(|item| mask(item, secrets)),
        _ => {}
    }
}

/// The private values to hide, the longest first, so that a value which contains another is
/// hidden whole.
fn secrets_of<'a>(request: &'a Request, also: &'a [String]) -> Vec<&'a str> {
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
    limit: usize,
) -> io::Result<PathBuf> {
    let document = masked_document(request, response, also);
    write(
        history,
        response.started,
        stem_of(request),
        &document,
        limit,
    )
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
    limit: usize,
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
        &document,
        limit,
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
    limit: usize,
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
        &document,
        limit,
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
    limit: usize,
) -> io::Result<PathBuf> {
    let started = SystemTime::now();
    let response = Response {
        version: "HTTP/1.1".into(),
        status: 0,
        reason: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
        elapsed_ms: 0,
        started,
        sent_cookie: None,
    };
    let mut document = masked_document(request, &response, &[]);
    let secrets = secrets_of(request, &[]);
    let mut message = Value::String(error.to_owned());
    mask(&mut message, &secrets);
    document["log"]["entries"][0]["_error"] = message;
    write(history, started, stem_of(request), &document, limit)
}

fn write(
    history: &Path,
    started: SystemTime,
    name: &str,
    document: &Value,
    limit: usize,
) -> io::Result<PathBuf> {
    fs::create_dir_all(history)?;
    let stem = format!(
        "{}-{}",
        clock::file_stamp(started),
        name.to_ascii_lowercase()
    );
    let mut path = history.join(format!("{stem}.har"));
    for n in 1.. {
        if !path.exists() {
            break;
        }
        path = history.join(format!("{stem}-{n}.har"));
    }
    fs::write(&path, serde_json::to_string_pretty(document)?)?;
    prune(history, limit);
    Ok(path)
}

/// The `.har` files of `history`, the oldest first.
pub fn files(history: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(history)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("har"))
        })
        .collect();
    files.sort();
    files
}

/// Removes the oldest files so that `limit` are left.
pub fn prune(history: &Path, limit: usize) {
    let files = files(history);
    let excess = files.len().saturating_sub(limit.max(1));
    for old in files.into_iter().take(excess) {
        // A file that cannot be removed stays in the history.
        let _ = fs::remove_file(old);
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
            200,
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
        let path = save_stream(dir.path(), &request, &response, facts, &[], 200)?;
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
        let first = save(&history, &request, &response, &[], 200)?;
        let second = save(&history, &request, &response, &[], 200)?;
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
        let path = save_websocket(dir.path(), &request, &response, &transcript, &facts, 200)?;
        assert!(
            path.to_string_lossy().ends_with("-websocket.har"),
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
}
