//! Turns the request under a line of a `.http` file into something that can be sent.

use super::{
    body, digest, graphql,
    scope::Scope,
    script::Script,
    syntax::{GRAPHQL, Origin, Protocol, Request, WEBSOCKET, blocks, split},
    vars::substitute,
    websocket,
};
use base64::Engine as _;
use std::{fs, path::Path};

/// `Authorization: Basic user password` becomes the encoded form; one token is left alone.
fn encode_basic(name: &str, value: String) -> String {
    if !name.eq_ignore_ascii_case("authorization") {
        return value;
    }
    let mut words = value.splitn(2, char::is_whitespace);
    let (Some(scheme), Some(credentials)) = (words.next(), words.next()) else {
        return value;
    };
    let credentials = credentials.trim();
    if !scheme.eq_ignore_ascii_case("basic") || !credentials.contains(char::is_whitespace) {
        return value;
    }
    let Some((user, password)) = credentials.split_once(char::is_whitespace) else {
        return value;
    };
    let pair = format!("{}:{}", user.trim(), password.trim());
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(pair)
    )
}

/// The body of a request: read from a file, a multipart or form body, or the lines as written.
fn build_body(
    lines: &[String],
    body_file: Option<&str>,
    content_type: Option<&str>,
    scope: &Scope<'_>,
    sensitive: &mut Vec<String>,
    directory: &Path,
) -> Result<Vec<u8>, String> {
    let read = |path: &str, sensitive: &mut Vec<String>| -> Result<Vec<u8>, String> {
        let path = directory.join(substitute(path, scope, sensitive)?);
        fs::read(&path)
            .map_err(|e| t!("http.error.body_file", path = path.display(), error = e).into_owned())
    };
    if let Some(path) = body_file {
        let bytes = read(path, sensitive)?;
        return match String::from_utf8(bytes) {
            Ok(text) => Ok(substitute(&text, scope, sensitive)?.into_bytes()),
            Err(raw) => Ok(raw.into_bytes()),
        };
    }
    let filled = lines
        .iter()
        .map(|line| substitute(line, scope, sensitive))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(boundary) = content_type.and_then(body::boundary) {
        let mut reader = |path: &str, fill: bool| {
            let mut bytes = read(path, &mut Vec::new())?;
            if fill && let Ok(text) = String::from_utf8(bytes.clone()) {
                bytes = substitute(&text, scope, &mut Vec::new())?.into_bytes();
            }
            Ok(bytes)
        };
        return body::multipart(&filled, &boundary, &mut reader);
    }
    if content_type.is_some_and(body::is_urlencoded) {
        return Ok(body::urlencoded(&filled).into_bytes());
    }
    Ok(filled.join("\n").into_bytes())
}

/// The body of a `GRAPHQL` request, as the JSON a server expects, and the header that says so.
///
/// `text` is what was written under the request line, variables filled in.
fn graphql_body(
    text: &[u8],
    headers: &mut Vec<(String, String)>,
    masked: &mut Vec<String>,
) -> Result<Vec<u8>, String> {
    let (query, variables) = graphql::split(&String::from_utf8_lossy(text))?;
    if query.is_empty() {
        return Err(t!("http.graphql.no_query").into_owned());
    }
    if graphql::has_subscription(&query) {
        return Err(t!("http.graphql.subscription").into_owned());
    }
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
    {
        headers.push(("Content-Type".into(), "application/json".into()));
    }
    // A private value that JSON writes differently (a quote or a backslash in it) must be
    // found in the history by the way it is written there.
    let escaped: Vec<String> = masked
        .iter()
        .filter_map(|secret| serde_json::to_string(secret).ok())
        .filter_map(|json| json.get(1..json.len() - 1).map(str::to_owned))
        .filter(|json| !masked.contains(json))
        .collect();
    masked.extend(escaped);
    Ok(graphql::payload(&query, variables))
}

/// The body of a `WEBSOCKET` request: its messages, one after another, with the separators
/// that make some of them wait. `url` must be a `ws` or `wss` address.
fn websocket_body(url: &str, text: &[u8]) -> Result<Vec<u8>, String> {
    let parsed = url::Url::parse(url)
        .map_err(|e| t!("http.error.url", url = url, error = e).into_owned())?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return Err(t!("http.ws.scheme").into_owned());
    }
    let messages = websocket::messages(&String::from_utf8_lossy(text))?;
    Ok(websocket::body(&messages).into_bytes())
}

/// The request at `line` (or the first one when that line is above all of them), with
/// the variables of `scope` filled in. A body read from `< path` is looked up under
/// `directory`.
///
/// # Errors
///
/// Fails when the file has no request, or a variable, a header or the body file is
/// not usable.
pub fn request_at(
    text: &str,
    line: usize,
    scope: &Scope<'_>,
    directory: &Path,
) -> Result<(String, Request), String> {
    let all = blocks(text);
    let block = all
        .iter()
        .rev()
        .find(|block| block.start <= line && split(block).is_some())
        .or_else(|| all.iter().find(|block| split(block).is_some()))
        .ok_or_else(|| t!("http.error.no_request_in_file").into_owned())?;
    let parts = split(block).ok_or_else(|| t!("http.error.no_request").into_owned())?;
    if let Some(error) = parts.script_errors.first() {
        return Err(error.clone());
    }
    let captures = parts.captures.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut masked = Vec::new();
    let sensitive = &mut masked;
    let url = substitute(&parts.target, scope, sensitive)?;
    let headers = parts
        .headers
        .iter()
        .map(|line| {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| t!("http.error.header_colon", line = line).into_owned())?;
            let name = name.trim().to_owned();
            let plain = substitute(value.trim(), scope, sensitive)?;
            let value = encode_basic(&name, plain.clone());
            if value != plain
                && sensitive
                    .iter()
                    .any(|secret| plain.contains(secret.as_str()))
            {
                // The encoded credentials give the secret away just as well.
                sensitive.extend(value.strip_prefix("Basic ").map(str::to_owned));
            }
            Ok((name, value))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut headers = headers;
    let digest = headers
        .iter()
        .position(|(name, value)| {
            name.eq_ignore_ascii_case("authorization") && digest::credentials(value).is_some()
        })
        .and_then(|at| digest::credentials(&headers.remove(at).1));
    let is_graphql = parts.method.eq_ignore_ascii_case(GRAPHQL);
    let is_websocket = parts.method.eq_ignore_ascii_case(WEBSOCKET);
    let content_type = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.as_str())
        .filter(|_| !is_graphql && !is_websocket);
    let body = build_body(
        &parts.body,
        parts.body_file.as_deref(),
        content_type,
        scope,
        sensitive,
        directory,
    )?;
    let mut method = parts.method;
    let (name, template) = if block.name.is_empty() {
        let template = format!("{method} {}", parts.target);
        (format!("{method} {url}"), template)
    } else {
        (block.name.clone(), String::new())
    };
    let (body, protocol) = if is_graphql {
        method = "POST".to_owned();
        (
            graphql_body(&body, &mut headers, sensitive)?,
            Protocol::GraphQl,
        )
    } else if is_websocket {
        // The handshake is a GET; the messages stay in the body.
        method = "GET".to_owned();
        (websocket_body(&url, &body)?, Protocol::WebSocket)
    } else {
        (body, Protocol::Http)
    };
    let request = Request {
        method,
        url,
        headers,
        body,
        directives: parts.directives,
        save: parts.save,
        captures,
        masked,
        digest,
        origin: Origin {
            template,
            ..Origin::default()
        },
        protocol,
    };
    Ok((name, request))
}

/// The scripts of one request, and why any could not be read.
pub struct Scripts {
    pub pre: Vec<Script>,
    pub post: Vec<Script>,
    pub name: String,
    pub errors: Vec<String>,
    /// The tokens the request asks for with `{{$auth.token("name")}}`.
    pub tokens: Vec<String>,
}

/// The scripts of the request at `line`, found the way [`request_at`] finds the request.
pub fn scripts_at(text: &str, line: usize) -> Option<Scripts> {
    let all = blocks(text);
    let block = all
        .iter()
        .rev()
        .find(|block| block.start <= line && split(block).is_some())
        .or_else(|| all.iter().find(|block| split(block).is_some()))?;
    let parts = split(block)?;
    let own: String = block
        .lines
        .iter()
        .map(|(_, line)| *line)
        .collect::<Vec<_>>()
        .join("\n");
    Some(Scripts {
        pre: parts.pre,
        post: parts.post,
        name: block.name.clone(),
        errors: parts.script_errors,
        tokens: super::vars::auth_names(&own),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{
        env::{Environment, Source, Value},
        scope::Captured,
        syntax::Save,
    };
    use std::{collections::BTreeMap, io};

    /// `request_at` where the project's environment holds `project`.
    fn request_at(
        text: &str,
        line: usize,
        project: &BTreeMap<String, String>,
        directory: &Path,
    ) -> Result<(String, Request), String> {
        let mut environment = Environment::default();
        for (name, text) in project {
            environment.project.insert(
                name.clone(),
                Value {
                    text: text.clone(),
                    source: Source::Project,
                },
            );
        }
        let captured = Captured::new();
        super::request_at(
            text,
            line,
            &Scope::new(text, &captured, &environment),
            directory,
        )
    }

    const FILE: &str = "@host = http://localhost:1
@token = abc

### Lista
GET {{host}}/items?limit=2
Accept: application/json
# komentarz
Authorization: Bearer {{token}}

### Dodaj
# @name nadpisana
POST {{host}}/items
Content-Type: application/json

{\"name\": \"{{token}}\"}


###
https://example.com/plain
";

    #[test]
    fn request_under_cursor_resolves_variables() {
        // A variable of the file wins over the project's environment.
        let mut environment = BTreeMap::new();
        environment.insert("host".to_owned(), "https://api.test".to_owned());
        environment.insert("extra".to_owned(), "1".to_owned());
        let (name, request) = request_at(FILE, 6, &environment, Path::new(".")).unwrap();
        assert_eq!(name, "Lista");
        assert_eq!(request.url, "http://localhost:1/items?limit=2");
        let (_, extra) = request_at("GET {{extra}}/x", 0, &environment, Path::new(".")).unwrap();
        assert_eq!(extra.url, "1/x");
        assert_eq!(
            request.headers,
            [
                ("Accept".to_owned(), "application/json".to_owned()),
                ("Authorization".to_owned(), "Bearer abc".to_owned())
            ]
        );
        let (_, post) = request_at(FILE, 14, &BTreeMap::new(), Path::new(".")).unwrap();
        assert_eq!(post.method, "POST");
        assert_eq!(post.url, "http://localhost:1/items");
        assert_eq!(post.body, b"{\"name\": \"abc\"}");
        let (_, first) = request_at(FILE, 0, &BTreeMap::new(), Path::new(".")).unwrap();
        assert_eq!(first.method, "GET");
        let error =
            request_at("GET {{missing}}/x", 0, &BTreeMap::new(), Path::new(".")).unwrap_err();
        assert!(error.contains("missing"), "{error}");
        assert!(request_at("# nic\n", 0, &BTreeMap::new(), Path::new(".")).is_err());
    }

    #[test]
    fn basic_credentials_are_encoded_but_a_token_is_not() {
        let encode = |value: &str| encode_basic("Authorization", value.to_owned());
        assert_eq!(encode("Basic user pass"), "Basic dXNlcjpwYXNz");
        assert_eq!(encode("Basic dXNlcjpwYXNz"), "Basic dXNlcjpwYXNz");
        assert_eq!(encode("Bearer a b"), "Bearer a b");
        assert_eq!(encode_basic("X-Other", "Basic a b".to_owned()), "Basic a b");
    }

    #[test]
    fn a_body_is_read_from_a_file_next_to_the_request_file() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("input.json"), "{\"a\": 1}")?;
        let text = "POST http://a.test\n\n< ./input.json\n>> out.json\n";
        let (_, request) =
            request_at(text, 0, &BTreeMap::new(), dir.path()).map_err(io::Error::other)?;
        assert_eq!(request.body, b"{\"a\": 1}");
        assert_eq!(request.save, Some(Save::Keep("out.json".into())));
        let missing = "POST http://a.test\n\n< ./nope.json\n";
        assert!(request_at(missing, 0, &BTreeMap::new(), dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn a_variable_with_spaces_inside_the_url_is_resolved() {
        let text = "GET http://a.test/x?id={{$random.integer(1, 100)}}\n";
        let (_, request) = request_at(text, 0, &BTreeMap::new(), Path::new(".")).unwrap();
        let id = request
            .url
            .rsplit('=')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert!((1..100).contains(&id), "{}", request.url);
    }

    #[test]
    fn scripts_are_read_apart_from_the_request_and_never_sent() {
        let text = "### A\n< {% request.variables.set('x', 1) %}\nPOST http://a.test\nContent-Type: text/plain\n\nbody\n\n> {%\n  client.log(1)\n%}\n";
        let (_, request) = request_at(text, 2, &BTreeMap::new(), Path::new(".")).unwrap();
        assert_eq!(request.body, b"body");
        assert_eq!(request.headers.len(), 1);
        let found = scripts_at(text, 2).expect("a request");
        assert_eq!((found.pre.len(), found.post.len()), (1, 1));
        assert_eq!(found.pre[0].line, 1);
        assert_eq!(found.post[0].line, 7);
        let open = "GET http://a.test\n\n> {% client.log(1)\n";
        let error = request_at(open, 0, &BTreeMap::new(), Path::new(".")).unwrap_err();
        assert!(error.contains("%}"), "{error}");
    }

    fn graphql(text: &str) -> Result<(String, Request), String> {
        let mut project = BTreeMap::new();
        project.insert("host".to_owned(), "http://api.test".to_owned());
        project.insert("id".to_owned(), "42".to_owned());
        request_at(text, 0, &project, Path::new("."))
    }

    #[test]
    fn a_graphql_request_becomes_a_post_with_the_query_and_the_variables() {
        let text = "GRAPHQL {{host}}/graphql\nAuthorization: Bearer t\n\nquery P($id: ID!) {\n  project(id: $id) { name }\n}\n\n{ \"id\": \"{{id}}\" }\n";
        let (name, request) = graphql(text).expect("a request");
        assert_eq!(name, "GRAPHQL http://api.test/graphql");
        assert_eq!(
            (request.method.as_str(), request.protocol),
            ("POST", Protocol::GraphQl)
        );
        assert_eq!(request.url, "http://api.test/graphql");
        assert!(
            request
                .headers
                .contains(&("Content-Type".to_owned(), "application/json".to_owned()))
        );
        let body: serde_json::Value = serde_json::from_slice(&request.body).expect("json");
        assert_eq!(body["variables"], serde_json::json!({"id": "42"}));
        assert!(
            body["query"]
                .as_str()
                .is_some_and(|q| q.starts_with("query P($id: ID!) {"))
        );
    }

    #[test]
    fn a_graphql_request_without_variables_or_with_its_own_content_type() {
        let text = "GRAPHQL {{host}}/g\nContent-Type: application/graphql-response+json\n\n{ viewer { id } }\n";
        let (_, request) = graphql(text).expect("a request");
        let body: serde_json::Value = serde_json::from_slice(&request.body).expect("json");
        assert_eq!(body, serde_json::json!({"query": "{ viewer { id } }"}));
        assert_eq!(request.headers.len(), 1);
    }

    #[test]
    fn a_graphql_request_that_cannot_be_sent_says_why() {
        let broken = graphql("GRAPHQL {{host}}/g\n\nquery { a }\n\n{ \"id\": }\n").unwrap_err();
        assert!(broken.contains("ariables"), "{broken}");
        let empty = graphql("GRAPHQL {{host}}/g\n").unwrap_err();
        assert!(empty.contains("query"), "{empty}");
        let subscription = graphql("GRAPHQL {{host}}/g\n\nsubscription { tick }\n").unwrap_err();
        assert!(subscription.contains("not supported"), "{subscription}");
    }

    #[test]
    fn a_secret_in_a_graphql_body_is_masked_the_way_json_writes_it() {
        let mut environment = Environment::default();
        environment.project.insert(
            "key".to_owned(),
            Value {
                text: "ab\"cd".to_owned(),
                source: Source::Private(std::path::PathBuf::from("p.json")),
            },
        );
        let captured = Captured::new();
        let text = "GRAPHQL http://a.test/g\n\nquery { a(k: {{key}}) }\n";
        let (_, request) = super::request_at(
            text,
            0,
            &Scope::new(text, &captured, &environment),
            Path::new("."),
        )
        .expect("a request");
        assert!(
            request.masked.contains(&"ab\\\"cd".to_owned()),
            "{:?}",
            request.masked
        );
    }

    fn websocket(text: &str) -> Result<(String, Request), String> {
        let mut project = BTreeMap::new();
        project.insert("host".to_owned(), "ws://chat.test".to_owned());
        project.insert("user".to_owned(), "michal".to_owned());
        request_at(text, 0, &project, Path::new("."))
    }

    #[test]
    fn a_websocket_request_keeps_its_messages_with_the_variables_filled_in() {
        let text = "WEBSOCKET {{host}}/chat\nAuthorization: Bearer {{user}}\nContent-Type: application/x-www-form-urlencoded\n\n{\"user\": \"{{user}}\"}\n=== wait-for-server\n{\"type\": \"join\"}\n";
        let (name, request) = websocket(text).expect("a request");
        assert_eq!(name, "WEBSOCKET ws://chat.test/chat");
        assert_eq!(
            (request.method.as_str(), request.protocol),
            ("GET", Protocol::WebSocket)
        );
        assert_eq!(request.url, "ws://chat.test/chat");
        assert_eq!(request.headers[0].1, "Bearer michal");
        let messages = crate::http::websocket::messages(&request.body_text()).expect("messages");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text, "{\"user\": \"michal\"}");
        assert!(messages[1].wait, "{messages:?}");
    }

    #[test]
    fn a_websocket_request_with_no_message_or_a_wrong_scheme_says_so() {
        let empty = websocket("WEBSOCKET {{host}}/chat\nAuthorization: Bearer t\n").unwrap_err();
        assert!(empty.contains("message"), "{empty}");
        let scheme = websocket("WEBSOCKET http://chat.test/chat\n\nhi\n").unwrap_err();
        assert!(scheme.contains("ws://"), "{scheme}");
        let separator = websocket("WEBSOCKET {{host}}/chat\n\nhi\n=== later\nthere\n").unwrap_err();
        assert!(separator.contains("later"), "{separator}");
        let waits = websocket("WEBSOCKET {{host}}/chat\n\nhi\n=== wait-for-server\n").unwrap_err();
        assert!(waits.contains("wait-for-server"), "{waits}");
    }
}
