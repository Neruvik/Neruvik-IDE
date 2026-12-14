//! The request history, saved as HAR 1.2 files so other tools can read it too.

use super::{clock, send::Response, syntax::Request};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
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

/// The HAR document with the values of `request.masked` and `also` (what the response
/// handed over) replaced by [`MASK`], so that the history holds no private value.
pub fn masked_document(request: &Request, response: &Response, also: &[String]) -> Value {
    let mut secrets: Vec<&str> = request
        .masked
        .iter()
        .chain(also)
        .map(String::as_str)
        .filter(|secret| secret.len() >= MIN_MASKED)
        .collect();
    // The longest first, so that a value which contains another is hidden whole.
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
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
    write(history, response.started, &request.method, &document, limit)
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
    write(history, response.started, &request.method, &document, limit)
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
    let mut secrets: Vec<&str> = request.masked.iter().map(String::as_str).collect();
    secrets.retain(|secret| secret.len() >= MIN_MASKED);
    let mut message = Value::String(error.to_owned());
    mask(&mut message, &secrets);
    document["log"]["entries"][0]["_error"] = message;
    write(history, started, &request.method, &document, limit)
}

fn write(
    history: &Path,
    started: SystemTime,
    method: &str,
    document: &Value,
    limit: usize,
) -> io::Result<PathBuf> {
    fs::create_dir_all(history)?;
    let stem = format!(
        "{}-{}",
        clock::file_stamp(started),
        method.to_ascii_lowercase()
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
}
