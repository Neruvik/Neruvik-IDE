//! `# @capture name = source`: a value read from a response into a variable that later
//! requests can use as `{{name}}`.
//!
//! The source is one of
//!
//! - `body`, the whole body, or `body.$.access_token`, a `JSONPath` into a JSON body;
//! - `header.Name`, a response header;
//! - `status`, the status code.
//!
//! The directive says what to take and leaves what to do with it to the request, so a
//! script engine can set the same variables later without changing existing files.
//! Nothing here touches the editor, so the module can move into a plugin.

use super::send::Response;
use serde_json::Value as Json;

/// What a capture reads from a response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The body, or the part of a JSON body a `JSONPath` points to.
    Body(Option<String>),
    Header(String),
    Status,
}

/// One `# @capture` directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub name: String,
    pub source: Source,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl Capture {
    /// Reads what follows `@capture`: `name = source`.
    ///
    /// # Errors
    ///
    /// Fails when the name is not a variable name or the source is not one of the forms
    /// above.
    pub fn parse(text: &str) -> Result<Self, String> {
        let invalid = || t!("http.capture.error.syntax", text = text).into_owned();
        let (name, source) = text
            .trim_start_matches('=')
            .split_once('=')
            .ok_or_else(invalid)?;
        let name = name.trim();
        let source = source.trim();
        if !valid_name(name) {
            return Err(invalid());
        }
        let source = if source == "status" {
            Source::Status
        } else if source == "body" {
            Source::Body(None)
        } else if let Some(path) = source.strip_prefix("body.") {
            // Check the path now, so a typo shows up when the request is prepared.
            path_steps(path)?;
            Source::Body(Some(path.to_owned()))
        } else if let Some(header) = source.strip_prefix("header.") {
            let header = header.trim();
            if header.is_empty() {
                return Err(invalid());
            }
            Source::Header(header.to_owned())
        } else {
            return Err(invalid());
        };
        Ok(Self {
            name: name.to_owned(),
            source,
        })
    }

    /// The value in `response`.
    ///
    /// # Errors
    ///
    /// Fails when the header or the part of the body is not there.
    pub fn extract(&self, response: &Response) -> Result<String, String> {
        let missing = |what: &str| {
            t!("http.capture.error.missing", name = self.name, what = what).into_owned()
        };
        match &self.source {
            Source::Status => Ok(response.status.to_string()),
            Source::Header(name) => response
                .header(name)
                .map(str::to_owned)
                .ok_or_else(|| missing(name)),
            Source::Body(None) => Ok(response.text()),
            Source::Body(Some(path)) => {
                let json: Json = serde_json::from_slice(&response.body).map_err(|_| {
                    t!("http.capture.error.not_json", name = self.name).into_owned()
                })?;
                let found = follow(&json, path)?.ok_or_else(|| missing(path))?;
                Ok(match found {
                    Json::String(text) => text.clone(),
                    Json::Null => return Err(missing(path)),
                    other => other.to_string(),
                })
            }
        }
    }
}

/// One step of a `JSONPath`.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
}

/// The steps of `$.a.b[0]['c d']`; the `$` may be left out after `body.`.
fn path_steps(path: &str) -> Result<Vec<Step>, String> {
    let unsupported = || t!("http.capture.error.path", path = path).into_owned();
    let mut rest = path.strip_prefix('$').ok_or_else(unsupported)?;
    let mut steps = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            let key = &after[..end];
            if key.is_empty() || key == "*" {
                return Err(unsupported());
            }
            steps.push(Step::Key(key.to_owned()));
            rest = &after[end..];
        } else if let Some(after) = rest.strip_prefix('[') {
            let (inside, tail) = after.split_once(']').ok_or_else(unsupported)?;
            let quoted = inside
                .strip_prefix('\'')
                .and_then(|text| text.strip_suffix('\''))
                .or_else(|| {
                    inside
                        .strip_prefix('"')
                        .and_then(|text| text.strip_suffix('"'))
                });
            steps.push(match quoted {
                Some(key) => Step::Key(key.to_owned()),
                None => Step::Index(inside.trim().parse().map_err(|_| unsupported())?),
            });
            rest = tail;
        } else {
            return Err(unsupported());
        }
    }
    Ok(steps)
}

/// The value `path` points to, or `None` when the document has nothing there.
pub(super) fn follow<'a>(json: &'a Json, path: &str) -> Result<Option<&'a Json>, String> {
    let mut current = json;
    for step in path_steps(path)? {
        let next = match step {
            Step::Key(key) => current.get(&key),
            Step::Index(index) => current.get(index),
        };
        let Some(next) = next else {
            return Ok(None);
        };
        current = next;
    }
    Ok(Some(current))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn response(body: &str) -> Response {
        Response {
            version: "HTTP/1.1".into(),
            status: 201,
            reason: "Created".into(),
            headers: vec![("X-Token".into(), "abc".into())],
            body: body.as_bytes().to_vec(),
            stored: None,
            elapsed_ms: 1,
            started: SystemTime::now(),
            sent_cookie: None,
        }
    }

    fn take(directive: &str, body: &str) -> Result<String, String> {
        Capture::parse(directive)?.extract(&response(body))
    }

    #[test]
    fn the_directive_names_a_variable_and_a_source() {
        assert_eq!(
            Capture::parse("token = body.$.access_token"),
            Ok(Capture {
                name: "token".into(),
                source: Source::Body(Some("$.access_token".into()))
            })
        );
        assert_eq!(
            Capture::parse("=session.id = header.X-Token").map(|c| c.source),
            Ok(Source::Header("X-Token".into()))
        );
        assert_eq!(
            Capture::parse("s = status").map(|c| c.source),
            Ok(Source::Status)
        );
        assert_eq!(
            Capture::parse("b = body").map(|c| c.source),
            Ok(Source::Body(None))
        );
        for bad in [
            "",
            "token",
            "= status",
            "a b = status",
            "t = nope",
            "t = header.",
            "t = body.access",
        ] {
            assert!(Capture::parse(bad).is_err(), "{bad}");
        }
        assert!(Capture::parse("t = body.$..a").is_err());
        assert!(Capture::parse("t = body.$[*]").is_err());
    }

    #[test]
    fn values_come_from_the_body_a_header_or_the_status() {
        let body = r#"{"access_token": "t0k", "user": {"id": 7, "tags": ["a", "b"], "x y": true, "none": null}}"#;
        assert_eq!(take("t = body.$.access_token", body).as_deref(), Ok("t0k"));
        assert_eq!(take("t = body.$.user.id", body).as_deref(), Ok("7"));
        assert_eq!(take("t = body.$.user.tags[1]", body).as_deref(), Ok("b"));
        assert_eq!(
            take("t = body.$['user']['x y']", body).as_deref(),
            Ok("true")
        );
        assert_eq!(
            take("t = body.$.user.tags", body).as_deref(),
            Ok(r#"["a","b"]"#)
        );
        assert_eq!(take("t = body.$", "5").as_deref(), Ok("5"));
        assert_eq!(take("t = body", "plain").as_deref(), Ok("plain"));
        assert_eq!(take("t = header.x-token", "").as_deref(), Ok("abc"));
        assert_eq!(take("t = status", "").as_deref(), Ok("201"));
    }

    #[test]
    fn a_missing_value_is_an_error_that_names_the_variable() {
        let body = r#"{"a": null, "list": []}"#;
        for directive in [
            "tok = body.$.nope",
            "tok = body.$.a",
            "tok = body.$.list[0]",
            "tok = header.Nope",
        ] {
            let error = take(directive, body).unwrap_err();
            assert!(error.contains("tok"), "{directive}: {error}");
        }
        let error = take("tok = body.$.a", "<html>").unwrap_err();
        assert!(error.contains("tok"), "{error}");
    }
}
