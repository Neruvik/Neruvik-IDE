//! Suggestions while typing in a `.http` file: methods, header names and values,
//! directives, and the variables a `{{` can refer to.

use super::{
    capture::Capture,
    syntax::{directive, request_line, variable, variables},
};
use std::ops::Range;

/// What a suggestion is, so the popup can show the right icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Method,
    Header,
    Value,
    Variable,
    Directive,
}

/// Text to put in place of the characters in `replace` (counted from the start of the
/// document).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub detail: String,
    pub kind: Kind,
    pub replace: Range<usize>,
    pub insert: String,
}

const METHODS: [(&str, &str); 11] = [
    ("GET", "Read a resource"),
    ("POST", "Create or submit"),
    ("PUT", "Replace a resource"),
    ("PATCH", "Change part of a resource"),
    ("DELETE", "Delete a resource"),
    ("HEAD", "Headers only"),
    ("OPTIONS", "Allowed methods"),
    ("QUERY", "Safe request with a body"),
    ("TRACE", "Echo the request"),
    ("GRAPHQL", "GraphQL query with variables"),
    ("WEBSOCKET", "WebSocket session with messages"),
];

/// The lines that separate the messages of a `WEBSOCKET` request.
const SEPARATORS: [(&str, &str); 2] = [
    ("===", "Start the next message"),
    (
        "=== wait-for-server",
        "Send the next message after the server has sent one",
    ),
];

const HEADERS: [&str; 24] = [
    "Accept",
    "Accept-Encoding",
    "Accept-Language",
    "Authorization",
    "Cache-Control",
    "Connection",
    "Content-Encoding",
    "Content-Length",
    "Content-Type",
    "Cookie",
    "Host",
    "If-Match",
    "If-Modified-Since",
    "If-None-Match",
    "Origin",
    "Pragma",
    "Range",
    "Referer",
    "User-Agent",
    "X-Api-Key",
    "X-Correlation-Id",
    "X-Forwarded-For",
    "X-Request-Id",
    "X-Requested-With",
];

const MEDIA_TYPES: [&str; 8] = [
    "application/json",
    "application/xml",
    "application/x-www-form-urlencoded",
    "application/octet-stream",
    "multipart/form-data",
    "text/plain",
    "text/html",
    "text/xml",
];

const DIRECTIVES: [(&str, &str); 8] = [
    ("no-redirect", "Return a redirect instead of following it"),
    ("no-log", "Keep the request out of the history"),
    (
        "no-cookie-jar",
        "Keep the cookies of the response out of the jar",
    ),
    (
        "foreach",
        "Send the request once for each element of a list",
    ),
    ("timeout", "Seconds to wait for the response"),
    ("connection-timeout", "Seconds to wait for the connection"),
    ("name", "Name the request"),
    ("capture", "Keep a part of the response as a variable"),
];

const DYNAMIC: [&str; 6] = [
    "$uuid",
    "$timestamp",
    "$isoTimestamp",
    "$randomInt",
    "$random.integer(1, 100)",
    "$env.",
];

/// The values suggested after a header's colon.
fn header_values(header: &str) -> Vec<&'static str> {
    match header.to_ascii_lowercase().as_str() {
        "content-type" => MEDIA_TYPES.to_vec(),
        "accept" => MEDIA_TYPES.iter().copied().chain(["*/*"]).collect(),
        "authorization" => vec!["Bearer ", "Basic "],
        "cache-control" => vec!["no-cache", "no-store", "max-age=0", "public", "private"],
        "accept-encoding" => vec!["gzip", "deflate", "br", "identity"],
        "connection" => vec!["keep-alive", "close"],
        "x-requested-with" => vec!["XMLHttpRequest"],
        _ => Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Head,
    Headers,
    Body,
}

/// Where a line that follows `before` falls in its request.
fn part_after(before: &str) -> Part {
    let mut part = Part::Head;
    for line in before.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("###") {
            part = Part::Head;
        } else {
            part = match part {
                Part::Head if request_line(trimmed).is_some() && variable(trimmed).is_none() => {
                    Part::Headers
                }
                Part::Headers if trimmed.is_empty() => Part::Body,
                other => other,
            };
        }
    }
    part
}

fn matching(prefix: &str, label: &str) -> bool {
    label.len() >= prefix.len()
        && label[..prefix.len()].eq_ignore_ascii_case(prefix)
        && label != prefix
}

fn variable_names(
    text: &str,
    environment: &[(String, String)],
    prefix: &str,
) -> Vec<(String, String)> {
    let mut names: Vec<(String, String)> = variables(text)
        .into_keys()
        .map(|name| (name, "File variable".to_owned()))
        .collect();
    for (name, detail) in environment {
        if !names.iter().any(|(known, _)| known == name) {
            names.push((name.clone(), detail.clone()));
        }
    }
    // A variable that a request of this file captures has no value until it has run.
    for capture in text
        .lines()
        .filter_map(|line| directive(line, "capture"))
        .filter_map(|rest| Capture::parse(rest).ok())
    {
        if !names.iter().any(|(known, _)| *known == capture.name) {
            names.push((capture.name, "Captured from a response".to_owned()));
        }
    }
    names.extend(
        DYNAMIC
            .iter()
            .map(|name| ((*name).to_owned(), "Dynamic".to_owned())),
    );
    names.retain(|(name, _)| matching(prefix, name));
    names
}

/// The suggestions at the caret, which is `cursor` characters into `text`. `environment`
/// lists the variables of the selected environment and the responses captured so far, each
/// with a note on where its value comes from.
pub fn suggestions(text: &str, cursor: usize, environment: &[(String, String)]) -> Vec<Suggestion> {
    let byte = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(index, _)| index);
    let (before, after) = text.split_at(byte);
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    let (above, line) = before.split_at(line_start);
    let at = |prefix: &str| cursor - prefix.chars().count()..cursor;

    // Inside `{{ … }}`: the names a variable can have.
    if let Some(open) = line
        .rfind("{{")
        .filter(|open| !line[*open..].contains("}}"))
    {
        let prefix = line[open + 2..].trim_start();
        let closed = after
            .trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .starts_with("}}");
        return variable_names(text, environment, prefix)
            .into_iter()
            .map(|(name, detail)| Suggestion {
                insert: if closed {
                    name.clone()
                } else {
                    format!("{name}}}}}")
                },
                label: name,
                detail,
                kind: Kind::Variable,
                replace: at(prefix),
            })
            .collect();
    }
    let trimmed = line.trim_start();
    // A directive in a comment: `# @no-…`.
    let directive = trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("//"))
        .map(str::trim_start)
        .and_then(|rest| rest.strip_prefix('@'));
    if let Some(prefix) = directive.filter(|prefix| !prefix.contains(char::is_whitespace)) {
        return DIRECTIVES
            .iter()
            .filter(|(name, _)| matching(prefix, name))
            .map(|(name, detail)| Suggestion {
                label: (*name).to_owned(),
                detail: (*detail).to_owned(),
                kind: Kind::Directive,
                replace: at(prefix),
                insert: (*name).to_owned(),
            })
            .collect();
    }
    if trimmed.starts_with(['#', '/', '@']) || trimmed.is_empty() {
        return Vec::new();
    }
    match part_after(above) {
        Part::Head if !trimmed.contains(char::is_whitespace) => METHODS
            .iter()
            .filter(|(name, _)| matching(trimmed, name))
            .map(|(name, detail)| Suggestion {
                label: (*name).to_owned(),
                detail: (*detail).to_owned(),
                kind: Kind::Method,
                replace: at(trimmed),
                insert: format!("{name} "),
            })
            .collect(),
        Part::Headers => header_suggestions(trimmed, &at(trimmed)),
        Part::Body if in_websocket_request(above) => SEPARATORS
            .iter()
            .filter(|(label, _)| matching(trimmed, label))
            .map(|(label, detail)| Suggestion {
                label: (*label).to_owned(),
                detail: (*detail).to_owned(),
                kind: Kind::Directive,
                replace: at(trimmed),
                insert: (*label).to_owned(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the request that `before` ends in is a `WEBSOCKET` one.
fn in_websocket_request(before: &str) -> bool {
    let block = before.rsplit("###").next().unwrap_or(before);
    block
        .lines()
        .map(str::trim)
        .find_map(request_line)
        .is_some_and(|(method, _)| method == super::syntax::WEBSOCKET)
}

/// A header's name before its colon, and its value after it.
fn header_suggestions(line: &str, whole: &Range<usize>) -> Vec<Suggestion> {
    let Some((name, rest)) = line.split_once(':') else {
        return HEADERS
            .iter()
            .filter(|header| matching(line, header))
            .map(|header| Suggestion {
                label: (*header).to_owned(),
                detail: "Header".to_owned(),
                kind: Kind::Header,
                replace: whole.clone(),
                insert: format!("{header}: "),
            })
            .collect();
    };
    let prefix = rest.trim_start();
    let cursor = whole.end;
    header_values(name.trim())
        .into_iter()
        .filter(|value| prefix.is_empty() || matching(prefix, value))
        .map(|value| Suggestion {
            label: value.to_owned(),
            detail: format!("{} value", name.trim()),
            kind: Kind::Value,
            replace: cursor - prefix.chars().count()..cursor,
            insert: value.to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Suggestions with the caret at `|`, as labels.
    fn labels(text: &str) -> Vec<String> {
        let cursor = text.find('|').expect("a caret");
        let text = text.replacen('|', "", 1);
        let cursor = text[..cursor].chars().count();
        suggestions(&text, cursor, &[("token".to_owned(), "Public".to_owned())])
            .into_iter()
            .map(|suggestion| suggestion.label)
            .collect()
    }

    #[test]
    fn a_request_line_starts_with_a_method() {
        assert_eq!(labels("###\nqu|"), ["QUERY"]);
        assert_eq!(labels("po|"), ["POST"]);
        assert!(labels("GET|").is_empty(), "already complete");
        assert_eq!(labels("GET http://a.test|"), Vec::<String>::new());
    }

    #[test]
    fn headers_and_their_values_are_suggested_after_the_request_line() {
        assert_eq!(labels("GET http://a.test\ncontent-t|"), ["Content-Type"]);
        assert_eq!(
            labels("GET http://a.test\nContent-Type: application/x|"),
            ["application/xml", "application/x-www-form-urlencoded"]
        );
        assert_eq!(
            labels("GET http://a.test\nAuthorization: |"),
            ["Bearer ", "Basic "]
        );
        assert!(
            labels("GET http://a.test\n\nCont|").is_empty(),
            "that is the body"
        );
        assert_eq!(
            labels("POST http://a.test\n\n{\"a\": |"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn variables_and_directives_are_suggested_where_they_apply() {
        let text = "@host = http://a.test\n\nGET {{h|";
        assert_eq!(labels(text), ["host"]);
        assert!(labels("GET {{|").contains(&"$uuid".to_owned()));
        assert!(labels("GET {{|").contains(&"token".to_owned()));
        assert_eq!(labels("# @no-r|\nGET http://a.test"), ["no-redirect"]);
        assert_eq!(labels("// @t|"), ["timeout"]);
        assert_eq!(labels("// @cap|"), ["capture"]);
        let captured = "# @capture jwt = body.$.token\nPOST http://a.test\n\n###\nGET {{j|";
        assert_eq!(labels(captured), ["jwt"]);
    }

    #[test]
    fn a_suggestion_replaces_what_was_typed_and_closes_a_variable() {
        let text = "@host = x\nGET {{ho";
        let cursor = text.chars().count();
        let found = suggestions(text, cursor, &[]);
        assert_eq!(found[0].replace, cursor - 2..cursor);
        assert_eq!(found[0].insert, "host}}");
        let closed = "@host = x\nGET {{ho}}";
        let found = suggestions(closed, cursor, &[]);
        assert_eq!(found[0].insert, "host");
        let method = suggestions("###\nget", 7, &[]);
        assert_eq!(
            (method[0].replace.clone(), method[0].insert.as_str()),
            (4..7, "GET ")
        );
    }

    #[test]
    fn websocket_is_a_method_and_its_body_offers_the_separators() {
        assert!(labels("WEBS|").contains(&"WEBSOCKET".to_owned()));
        let body = "WEBSOCKET ws://a.test/x\n\nhi\n=|";
        assert_eq!(labels(body), ["===", "=== wait-for-server"]);
        assert_eq!(
            labels("WEBSOCKET ws://a.test/x\n\nhi\n===|"),
            ["=== wait-for-server"]
        );
        // An ordinary body offers nothing.
        assert_eq!(
            labels("POST http://a.test/x\n\nhi\n=|"),
            Vec::<String>::new()
        );
    }
}
