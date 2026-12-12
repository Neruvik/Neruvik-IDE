//! The request history, saved as HAR 1.2 files so other tools can read it too.

use super::{clock, send::Response, syntax::Request};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Where the history of a project lives, below its data folder.
pub const HISTORY_DIR: &str = "http/history";

fn pairs(items: &[(String, String)]) -> Vec<Value> {
    items
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect()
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
        "cookies": [],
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
        har_request["postData"] = json!({"mimeType": mime, "text": request.body});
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
                "cookies": [],
                "headers": pairs(&response.headers),
                "content": {"size": response.body.len(), "mimeType": mime, "text": response.text()},
                "redirectURL": response.header("location").unwrap_or_default(),
                "headersSize": -1,
                "bodySize": response.body.len(),
            },
            "cache": {},
            "timings": {"send": 0, "wait": response.elapsed_ms, "receive": 0},
        }],
    }})
}

/// Writes the exchange as a new `.har` file in `history`, named by its time and method.
///
/// # Errors
///
/// Fails when the folder or the file cannot be written.
pub fn save(history: &Path, request: &Request, response: &Response) -> io::Result<PathBuf> {
    fs::create_dir_all(history)?;
    let stem = format!(
        "{}-{}",
        clock::file_stamp(response.started),
        request.method.to_ascii_lowercase()
    );
    let mut path = history.join(format!("{stem}.har"));
    for n in 1.. {
        if !path.exists() {
            break;
        }
        path = history.join(format!("{stem}-{n}.har"));
    }
    let text = serde_json::to_string_pretty(&document(request, response))?;
    fs::write(&path, text)?;
    Ok(path)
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
    fn each_exchange_gets_its_own_file() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let history = dir.path().join("http/history");
        let (request, response) = exchange();
        let first = save(&history, &request, &response)?;
        let second = save(&history, &request, &response)?;
        assert_ne!(first, second);
        assert_eq!(first.extension().and_then(|e| e.to_str()), Some("har"));
        let text = fs::read_to_string(&second)?;
        let parsed: Value = serde_json::from_str(&text)?;
        assert_eq!(parsed["log"]["entries"][0]["response"]["status"], 201);
        Ok(())
    }
}
