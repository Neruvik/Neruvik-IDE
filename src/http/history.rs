//! Reading the history back: the HAR files in `.neruvik/http/history`, turned into rows for
//! the history view, into `.http` text and cURL commands, and compared in a line diff.
//!
//! Nothing here touches the editor or the network, so the module can move into a plugin.

use super::{
    body_file, clock, curl,
    format::pretty_body,
    har,
    syntax::{GRAPHQL, Origin, Protocol, Request, WEBSOCKET},
    websocket::{self, Close, Direction, Kind, Message, Outgoing},
};
use base64::Engine as _;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// One exchange of the history, as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// The HAR file.
    pub path: PathBuf,
    /// Seconds since 1970 when the request was sent.
    pub started: u64,
    pub method: String,
    pub url: String,
    /// 0 when the request got no response.
    pub status: u16,
    pub error: Option<String>,
    pub elapsed_ms: u64,
    pub size: u64,
    /// Where the request was written; empty for a HAR file from another tool.
    pub origin: Origin,
    pub protocol: Protocol,
    /// How many events a followed stream received.
    pub events: Option<usize>,
    /// How many text and binary messages a WebSocket session sent and received.
    pub messages: Option<usize>,
}

impl Summary {
    /// What the list shows in the method column: `GQL` for a GraphQL request, `SSE` for a stream.
    pub fn label(&self) -> &str {
        self.protocol.label(&self.method)
    }

    /// `/path?query` of the URL, as the list shows it.
    pub fn target(&self) -> String {
        url::Url::parse(&self.url).map_or_else(
            |_| self.url.clone(),
            |parsed| match parsed.query() {
                Some(query) => format!("{}?{query}", parsed.path()),
                None => parsed.path().to_owned(),
            },
        )
    }
}

/// An exchange with its headers and bodies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    pub summary: Summary,
    pub status_text: String,
    pub request_headers: Vec<(String, String)>,
    /// The cookies that were sent, those of the cookie jar included.
    pub request_cookies: Vec<(String, String)>,
    pub request_body: String,
    pub response_headers: Vec<(String, String)>,
    pub response_body: String,
    /// The file that holds the body, when the exchange has one: `content._file` of the HAR entry.
    pub response_file: Option<PathBuf>,
    /// The messages of a WebSocket session, in order.
    pub messages: Vec<Message>,
    /// How a WebSocket session closed.
    pub close: Option<Close>,
}

fn headers(list: &Value) -> Vec<(String, String)> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|header| {
            (
                header["name"].as_str().unwrap_or_default().to_owned(),
                header["value"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// A duration in milliseconds that HAR gives as a number, never below zero.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a time in milliseconds, clamped to zero or more"
)]
fn millis(time: f64) -> u64 {
    time.max(0.0) as u64
}

/// `2026-12-12T10:31:07.123Z` as seconds since 1970.
fn parse_started(text: &str) -> u64 {
    let digits: Vec<u64> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect();
    let [year, month, day, hour, minute, second, ..] = digits.as_slice() else {
        return 0;
    };
    clock::seconds_of(
        i64::try_from(*year).unwrap_or(0),
        i64::try_from(*month).unwrap_or(1),
        i64::try_from(*day).unwrap_or(1),
    ) + hour * 3600
        + minute * 60
        + second
}

/// The start of a body file that holds text, as much as the history shows.
fn text_start(file: &Path, mime: Option<&str>) -> String {
    use std::io::Read as _;
    let mut head = Vec::new();
    let read = fs::File::open(file)
        .and_then(|file| file.take(body_file::HAR_TEXT_LIMIT).read_to_end(&mut head))
        .is_ok();
    if read && body_file::kind(mime, &head) == body_file::Kind::Text {
        String::from_utf8_lossy(&head).into_owned()
    } else {
        String::new()
    }
}

/// Reads a HAR file; none when it is not one or has no entry.
pub fn read(path: &Path) -> Option<Detail> {
    let text = fs::read_to_string(path).ok()?;
    let document: Value = serde_json::from_str(&text).ok()?;
    let entry = document["log"]["entries"].as_array()?.first()?;
    let request = &entry["request"];
    let response = &entry["response"];
    let origin = &entry["_neruvik"];
    let status = u16::try_from(response["status"].as_u64().unwrap_or(0)).unwrap_or(0);
    let file = har::body_path(path);
    let body = match response["content"]["text"].as_str() {
        Some(text) => text.to_owned(),
        None => file.as_deref().map_or_else(String::new, |file| {
            text_start(file, response["content"]["mimeType"].as_str())
        }),
    };
    let size = response["content"]["size"]
        .as_u64()
        .unwrap_or(body.len() as u64);
    Some(Detail {
        summary: Summary {
            path: path.to_path_buf(),
            started: parse_started(entry["startedDateTime"].as_str().unwrap_or_default()),
            method: request["method"].as_str().unwrap_or("GET").to_owned(),
            url: request["url"].as_str().unwrap_or_default().to_owned(),
            status,
            error: entry["_error"].as_str().map(str::to_owned),
            elapsed_ms: entry["time"].as_f64().map_or(0, millis),
            size,
            origin: Origin {
                file: origin["file"].as_str().unwrap_or_default().to_owned(),
                line: usize::try_from(origin["line"].as_u64().unwrap_or(0)).unwrap_or(0),
                name: origin["name"].as_str().unwrap_or_default().to_owned(),
                environment: origin["environment"].as_str().map(str::to_owned),
                template: origin["template"].as_str().unwrap_or_default().to_owned(),
            },
            protocol: Protocol::from_name(origin["kind"].as_str().unwrap_or_default()),
            events: origin["events"]
                .as_u64()
                .and_then(|events| usize::try_from(events).ok()),
            messages: origin["messages"]
                .as_u64()
                .and_then(|messages| usize::try_from(messages).ok()),
        },
        status_text: response["statusText"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        request_headers: headers(&request["headers"]),
        request_cookies: headers(&request["cookies"]),
        request_body: request["postData"]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        response_headers: headers(&response["headers"]),
        response_body: body,
        response_file: file,
        messages: entry["_webSocketMessages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(socket_message)
            .collect(),
        close: socket_close(origin),
    })
}

/// A message of Chrome's `_webSocketMessages`: its direction, time, opcode and data.
fn socket_message(entry: &Value) -> Option<Message> {
    let direction = match entry["type"].as_str()? {
        "send" => Direction::Sent,
        "receive" => Direction::Received,
        _ => return None,
    };
    let kind = Kind::from_opcode(entry["opcode"].as_u64()?)?;
    let text = entry["data"].as_str().unwrap_or_default();
    let data = if kind == Kind::Text {
        text.as_bytes().to_vec()
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .unwrap_or_default()
    };
    let seconds = entry["time"].as_f64().unwrap_or(0.0).max(0.0);
    let at = UNIX_EPOCH + Duration::from_secs_f64(seconds);
    Some(Message {
        at,
        direction,
        kind,
        size: data.len(),
        data,
    })
}

/// How a session closed, from the `_neruvik` field.
fn socket_close(origin: &Value) -> Option<Close> {
    let code = u16::try_from(origin["closeCode"].as_u64()?).ok()?;
    Some(Close {
        by_server: origin["closedBy"].as_str() == Some("server"),
        code,
        reason: origin["closeReason"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

/// `known` brought up to date with the files of `history`: a HAR file is never changed after
/// it is written, so only the new ones are read; the ones that are gone are dropped.
pub fn refresh(history: &Path, known: Vec<Summary>) -> Vec<Summary> {
    let files = har::files(history);
    let mut entries: Vec<Summary> = known
        .into_iter()
        .filter(|entry| files.contains(&entry.path))
        .collect();
    let new: Vec<Summary> = files
        .iter()
        .filter(|path| !entries.iter().any(|entry| &entry.path == *path))
        .filter_map(|path| read(path))
        .map(|detail| detail.summary)
        .collect();
    entries.extend(new);
    entries.sort_by(|a, b| b.started.cmp(&a.started).then(b.path.cmp(&a.path)));
    entries
}

/// Removes every exchange of the history, with the files of its folder; how many went.
pub fn clear(history: &Path) -> usize {
    har::files(history)
        .into_iter()
        .filter(|path| har::remove(path).is_ok())
        .count()
}

impl Detail {
    fn content_type(headers: &[(String, String)]) -> Option<&str> {
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.as_str())
    }

    /// The request, with the values the history masked as they stand (`***`).
    pub fn request(&self) -> Request {
        Request {
            method: self.summary.method.clone(),
            url: self.summary.url.clone(),
            headers: self.request_headers.clone(),
            body: self.request_body.clone().into_bytes(),
            origin: self.summary.origin.clone(),
            protocol: self.summary.protocol,
            ..Request::default()
        }
    }

    /// The query and the variables of a GraphQL request, from its JSON body.
    fn graphql_parts(&self) -> Option<(String, Option<String>)> {
        if self.summary.protocol != Protocol::GraphQl {
            return None;
        }
        let body: Value = serde_json::from_str(&self.request_body).ok()?;
        let query = body.get("query")?.as_str()?.to_owned();
        let variables = body
            .get("variables")
            .filter(|variables| !variables.is_null())
            .map(Value::to_string);
        Some((query, variables))
    }

    /// The messages of a WebSocket request, as written under it: the body of the request, or,
    /// for an entry that came from another tool, the text messages that were sent.
    fn websocket_body(&self) -> String {
        if !self.request_body.trim().is_empty() {
            return self.request_body.clone();
        }
        let sent: Vec<Outgoing> = self
            .messages
            .iter()
            .filter(|message| message.direction == Direction::Sent && message.kind == Kind::Text)
            .map(|message| Outgoing {
                wait: false,
                text: String::from_utf8_lossy(&message.data).into_owned(),
            })
            .collect();
        websocket::body(&sent)
    }

    /// The request as text for a `.http` file, under a `###` line with its name.
    pub fn to_http(&self) -> String {
        let socket = self.summary.protocol == Protocol::WebSocket;
        let graphql = self.graphql_parts();
        let name = if self.summary.origin.name.is_empty() {
            format!("{} {}", self.summary.method, self.summary.target())
        } else {
            self.summary.origin.name.clone()
        };
        let mut lines = vec![
            format!("### {name}"),
            format!(
                "{} {}",
                if graphql.is_some() {
                    GRAPHQL
                } else if socket {
                    WEBSOCKET
                } else {
                    &self.summary.method
                },
                self.summary.url
            ),
        ];
        lines.extend(
            self.request_headers
                .iter()
                .filter(|(name, value)| {
                    // A GRAPHQL request adds its JSON content type itself.
                    let added = graphql.is_some()
                        && name.eq_ignore_ascii_case("content-type")
                        && value.eq_ignore_ascii_case("application/json");
                    let known = name.eq_ignore_ascii_case("content-length")
                        || name.eq_ignore_ascii_case("host");
                    // The client writes these itself.
                    let upgrade = socket
                        && (name.eq_ignore_ascii_case("connection")
                            || name.eq_ignore_ascii_case("upgrade")
                            || name.to_ascii_lowercase().starts_with("sec-websocket-")
                                && !name.eq_ignore_ascii_case("sec-websocket-protocol"));
                    !(known || added || upgrade)
                })
                .map(|(name, value)| format!("{name}: {value}")),
        );
        if let Some((query, variables)) = graphql {
            lines.push(String::new());
            lines.extend(query.lines().map(str::to_owned));
            if let Some(variables) = variables {
                lines.push(String::new());
                lines.push(variables);
            }
        } else if socket {
            lines.push(String::new());
            lines.extend(self.websocket_body().lines().map(str::to_owned));
        } else if !self.request_body.is_empty() {
            lines.push(String::new());
            lines.extend(self.request_body.lines().map(str::to_owned));
        }
        lines.push(String::new());
        lines.join("\n")
    }

    /// The request as a cURL command.
    pub fn to_curl(&self) -> String {
        curl::from_request(&self.request())
    }

    /// The response body, laid out as its content type says.
    pub fn response_pretty(&self) -> String {
        pretty_body(
            &self.response_body,
            Self::content_type(&self.response_headers),
        )
    }
}

/// A run of lines of two responses: the same in both, or different.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hunk {
    Same(Vec<String>),
    Changed { a: Vec<String>, b: Vec<String> },
}

/// The lines of `a` and `b` as hunks, by the longest common subsequence.
pub fn diff_lines(a: &[String], b: &[String]) -> Vec<Hunk> {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (middle_a, middle_b) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    let mut hunks = Vec::new();
    let push_same = |lines: &[String], hunks: &mut Vec<Hunk>| {
        if !lines.is_empty() {
            hunks.push(Hunk::Same(lines.to_vec()));
        }
    };
    push_same(&a[..prefix], &mut hunks);
    hunks.extend(diff_middle(middle_a, middle_b));
    push_same(&a[a.len() - suffix..], &mut hunks);
    hunks
}

/// The hunks of two runs of lines that share no first or last line.
fn diff_middle(a: &[String], b: &[String]) -> Vec<Hunk> {
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    // A table that is too big would cost more than a diff is worth.
    if a.len().saturating_mul(b.len()) > 4_000_000 {
        return vec![Hunk::Changed {
            a: a.to_vec(),
            b: b.to_vec(),
        }];
    }
    let width = b.len() + 1;
    let mut table = vec![0_u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if a[i] == b[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut removed: Vec<String> = Vec::new();
    let mut added: Vec<String> = Vec::new();
    let flush = |removed: &mut Vec<String>, added: &mut Vec<String>, hunks: &mut Vec<Hunk>| {
        if !removed.is_empty() || !added.is_empty() {
            hunks.push(Hunk::Changed {
                a: std::mem::take(removed),
                b: std::mem::take(added),
            });
        }
    };
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            flush(&mut removed, &mut added, &mut hunks);
            match hunks.last_mut() {
                Some(Hunk::Same(lines)) => lines.push(a[i].clone()),
                _ => hunks.push(Hunk::Same(vec![a[i].clone()])),
            }
            i += 1;
            j += 1;
        } else if j < b.len()
            && (i == a.len() || table[i * width + j + 1] >= table[(i + 1) * width + j])
        {
            added.push(b[j].clone());
            j += 1;
        } else {
            removed.push(a[i].clone());
            i += 1;
        }
    }
    flush(&mut removed, &mut added, &mut hunks);
    hunks
}

/// Two exchanges side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub a: Detail,
    pub b: Detail,
    pub headers: Vec<Hunk>,
    pub body: Vec<Hunk>,
}

/// How many rows of `hunks` differ: a changed hunk counts the taller of its sides.
pub fn changes(hunks: &[Hunk]) -> usize {
    hunks
        .iter()
        .map(|hunk| match hunk {
            Hunk::Same(_) => 0,
            Hunk::Changed { a, b } => a.len().max(b.len()),
        })
        .sum()
}

fn sorted_headers(detail: &Detail) -> Vec<String> {
    let mut lines: Vec<String> = detail
        .response_headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    lines.sort_by_key(|line| line.to_ascii_lowercase());
    lines
}

/// Compares the responses of `a` and `b`: their headers by name, their bodies by line.
pub fn compare(a: Detail, b: Detail) -> Comparison {
    let headers = diff_lines(&sorted_headers(&a), &sorted_headers(&b));
    let lines = |detail: &Detail| -> Vec<String> {
        detail
            .response_pretty()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let body = diff_lines(&lines(&a), &lines(&b));
    Comparison {
        a,
        b,
        headers,
        body,
    }
}

impl Comparison {
    /// The same two exchanges with the sides exchanged.
    pub fn swapped(self) -> Self {
        compare(self.b, self.a)
    }
}

/// The time of an entry on the clock of the person, as `(year, month, day, hour, minute,
/// second)`.
pub fn local_time(started: u64) -> (i64, u32, u32, u32, u32, u32) {
    clock::local_civil(UNIX_EPOCH + Duration::from_secs(started))
}

/// The day of `time` on the clock of the person, as a count of days.
pub fn local_day(time: SystemTime) -> i64 {
    let (year, month, day, ..) = clock::local_civil(time);
    i64::try_from(clock::seconds_of(year, i64::from(month), i64::from(day)) / 86_400).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::send::Response;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    fn exchange(status: u16, body: &str) -> (Request, Response) {
        let request = Request {
            method: "POST".into(),
            url: "http://a.test/api/projects?x=1".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: b"{\"name\": \"kern\"}".to_vec(),
            origin: Origin {
                file: "requests.http".into(),
                line: 6,
                name: "Create".into(),
                environment: Some("dev".into()),
                template: String::new(),
            },
            ..Request::default()
        };
        let response = Response {
            version: "HTTP/1.1".into(),
            status,
            reason: String::new(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
            stored: None,
            elapsed_ms: 142,
            started: SystemTime::now(),
            sent_cookie: None,
        };
        (request, response)
    }

    #[test]
    fn saved_exchanges_are_read_back_with_where_they_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let (request, response) = exchange(200, "{\"id\": 42}");
        har::save(
            dir.path(),
            &request,
            &response,
            &[],
            har::Retention::entries(200),
        )
        .unwrap();
        let (request, _) = exchange(0, "");
        har::save_failure(
            dir.path(),
            &request,
            "connection refused",
            har::Retention::entries(200),
        )
        .unwrap();
        let entries = refresh(dir.path(), Vec::new());
        assert_eq!(entries.len(), 2);
        let ok = entries.iter().find(|entry| entry.status == 200).unwrap();
        assert_eq!(
            (ok.method.as_str(), ok.target().as_str()),
            ("POST", "/api/projects?x=1")
        );
        assert_eq!(ok.origin.file, "requests.http");
        assert_eq!(ok.origin.environment.as_deref(), Some("dev"));
        assert_eq!((ok.elapsed_ms, ok.size), (142, 10));
        assert!(ok.started > 1_700_000_000);
        let failed = entries.iter().find(|entry| entry.status == 0).unwrap();
        assert_eq!(failed.error.as_deref(), Some("connection refused"));
        let detail = read(&ok.path).unwrap();
        assert_eq!(detail.response_body, "{\"id\": 42}");
        assert_eq!(clear(dir.path()), 2);
        assert_eq!(refresh(dir.path(), Vec::new()), []);
    }

    #[test]
    fn an_entry_goes_back_into_a_http_file_and_into_curl() {
        let dir = tempfile::tempdir().unwrap();
        let (request, response) = exchange(200, "{}");
        let path = har::save(
            dir.path(),
            &request,
            &response,
            &[],
            har::Retention::entries(200),
        )
        .unwrap();
        let detail = read(&path).unwrap();
        assert_eq!(
            detail.to_http(),
            "### Create\nPOST http://a.test/api/projects?x=1\nContent-Type: application/json\n\n{\"name\": \"kern\"}\n"
        );
        assert_eq!(
            detail.to_curl(),
            "curl -L -X POST 'http://a.test/api/projects?x=1' -H 'Content-Type: application/json' --data-binary '{\"name\": \"kern\"}'"
        );
        // What the history holds can be sent again from a file.
        let text = detail.to_http();
        assert_eq!(crate::http::request_lines(&text), [1]);
    }

    #[test]
    fn two_responses_are_compared_by_header_and_by_line() {
        let dir = tempfile::tempdir().unwrap();
        let (request, mut bad) = exchange(
            500,
            "{\"error\": \"internal\", \"message\": \"db timeout\"}",
        );
        bad.headers
            .push(("Date".into(), "Sat, 12 Dec 2026 10:28:42 GMT".into()));
        let first = har::save(
            dir.path(),
            &request,
            &bad,
            &[],
            har::Retention::entries(200),
        )
        .unwrap();
        let (request, mut good) =
            exchange(200, "{\"id\": 42, \"name\": \"kern\", \"private\": true}");
        good.headers
            .push(("Date".into(), "Sat, 12 Dec 2026 10:31:07 GMT".into()));
        let second = har::save(
            dir.path(),
            &request,
            &good,
            &[],
            har::Retention::entries(200),
        )
        .unwrap();
        let compared = compare(read(&first).unwrap(), read(&second).unwrap());
        assert_eq!(changes(&compared.headers), 1);
        assert_eq!(changes(&compared.body), 3);
        let swapped = compared.swapped();
        assert_eq!(swapped.a.summary.status, 200);
        assert_eq!(changes(&swapped.body), 3);
    }

    #[test]
    fn a_line_diff_groups_what_changed_and_keeps_what_did_not() {
        let a = lines("{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}");
        let b = lines("{\n  \"a\": 1,\n  \"x\": 9,\n  \"y\": 8,\n  \"c\": 3\n}");
        assert_eq!(
            diff_lines(&a, &b),
            [
                Hunk::Same(lines("{\n  \"a\": 1,")),
                Hunk::Changed {
                    a: lines("  \"b\": 2,"),
                    b: lines("  \"x\": 9,\n  \"y\": 8,")
                },
                Hunk::Same(lines("  \"c\": 3\n}")),
            ]
        );
        assert_eq!(diff_lines(&a, &a), [Hunk::Same(a.clone())]);
        assert_eq!(changes(&diff_lines(&a, &[])), 5);
        assert_eq!(diff_lines(&[], &[]), []);
    }

    #[test]
    fn started_times_are_read_from_har_dates() {
        assert_eq!(parse_started("2027-01-15T08:00:00.123Z"), 1_800_000_000);
        assert_eq!(parse_started("nonsense"), 0);
    }
}
