//! cURL commands to and from `.http` requests.
//!
//! Pasting `curl …` into a `.http` file turns it into a request; "Copy as cURL" goes the
//! other way. Nothing here touches the editor or the network, so the module can move into a
//! plugin.

use super::{body, syntax::Request};
use base64::Engine as _;

/// The boundary of the multipart bodies made from `-F` options.
pub const BOUNDARY: &str = "NeruvikFormBoundary";

/// Whether `text` looks like a cURL command: it starts with the word `curl`.
pub fn looks_like_curl(text: &str) -> bool {
    let text = text.trim_start();
    text.strip_prefix("curl")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// The words of a shell command line: single and double quotes, `$'…'` strings, backslash
/// escapes and line continuations are understood.
fn words(command: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some('\r') => {
                    chars.next_if_eq(&'\n');
                }
                Some(next) => {
                    current.push(next);
                    started = true;
                }
            },
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(next) => current.push(next),
                        None => return Err(t!("http.curl.unclosed").into_owned()),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('\n') => {}
                            Some(next @ ('"' | '\\' | '$' | '`')) => current.push(next),
                            Some(next) => {
                                current.push('\\');
                                current.push(next);
                            }
                            None => return Err(t!("http.curl.unclosed").into_owned()),
                        },
                        Some(next) => current.push(next),
                        None => return Err(t!("http.curl.unclosed").into_owned()),
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => current.push('\n'),
                            Some('t') => current.push('\t'),
                            Some('r') => current.push('\r'),
                            Some(next) => current.push(next),
                            None => return Err(t!("http.curl.unclosed").into_owned()),
                        },
                        Some(next) => current.push(next),
                        None => return Err(t!("http.curl.unclosed").into_owned()),
                    }
                }
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(current);
    }
    Ok(words)
}

/// Options that take no value, so that the word after them is not taken for one.
const FLAGS: [&str; 24] = [
    "-s",
    "--silent",
    "-S",
    "--show-error",
    "-v",
    "--verbose",
    "-i",
    "--include",
    "-f",
    "--fail",
    "--compressed",
    "-N",
    "--no-buffer",
    "-g",
    "--globoff",
    "--http1.1",
    "--http2",
    "-#",
    "--progress-bar",
    "-O",
    "--remote-name",
    "--basic",
    "--anyauth",
    "--tr-encode",
];

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag for each cURL option that changes the request"
)]
struct Command {
    method: Option<String>,
    url: Option<String>,
    headers: Vec<(String, String)>,
    data: Vec<String>,
    urlencode: Vec<String>,
    forms: Vec<String>,
    user: Option<String>,
    digest: bool,
    location: bool,
    insecure: bool,
    head: bool,
    get: bool,
    json: bool,
    timeout: Option<String>,
    connect_timeout: Option<String>,
    output: Option<String>,
}

/// Splits `--name=value` and glued short options such as `-XPOST` into the option and value.
fn split_option(word: &str) -> (String, Option<String>) {
    if let Some(long) = word.strip_prefix("--") {
        return match long.split_once('=') {
            Some((name, value)) => (format!("--{name}"), Some(value.to_owned())),
            None => (word.to_owned(), None),
        };
    }
    let mut chars = word.chars();
    if let (Some('-'), Some(letter)) = (chars.next(), chars.next()) {
        let rest: String = chars.collect();
        if !rest.is_empty() && "XHdFuAbeomT".contains(letter) {
            return (format!("-{letter}"), Some(rest));
        }
    }
    (word.to_owned(), None)
}

fn parse(words: Vec<String>) -> Result<Command, String> {
    let mut command = Command::default();
    let mut words = words.into_iter();
    // The word `curl` itself.
    words.next();
    while let Some(word) = words.next() {
        if !word.starts_with('-') || word == "-" {
            command.url.get_or_insert(word);
            continue;
        }
        let (name, glued) = split_option(&word);
        if FLAGS.contains(&name.as_str()) {
            continue;
        }
        let value = |words: &mut std::vec::IntoIter<String>| {
            glued
                .clone()
                .or_else(|| words.next())
                .ok_or_else(|| t!("http.curl.missing_value", option = name).into_owned())
        };
        match name.as_str() {
            "-X" | "--request" => command.method = Some(value(&mut words)?.to_ascii_uppercase()),
            "-H" | "--header" => {
                let header = value(&mut words)?;
                if let Some((key, text)) = header.split_once(':') {
                    command
                        .headers
                        .push((key.trim().to_owned(), text.trim().to_owned()));
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                command.data.push(value(&mut words)?);
            }
            "--data-urlencode" => command.urlencode.push(value(&mut words)?),
            "--json" => {
                command.data.push(value(&mut words)?);
                command.json = true;
            }
            "-F" | "--form" | "--form-string" => command.forms.push(value(&mut words)?),
            "-u" | "--user" => command.user = Some(value(&mut words)?),
            "--digest" => command.digest = true,
            "-L" | "--location" | "--location-trusted" => command.location = true,
            "-k" | "--insecure" => command.insecure = true,
            "-I" | "--head" => command.head = true,
            "-G" | "--get" => command.get = true,
            "-A" | "--user-agent" => {
                let agent = value(&mut words)?;
                command.headers.push(("User-Agent".into(), agent));
            }
            "-e" | "--referer" => {
                let referer = value(&mut words)?;
                command.headers.push(("Referer".into(), referer));
            }
            "-b" | "--cookie" => {
                let cookie = value(&mut words)?;
                command.headers.push(("Cookie".into(), cookie));
            }
            "-m" | "--max-time" => command.timeout = Some(value(&mut words)?),
            "--connect-timeout" => command.connect_timeout = Some(value(&mut words)?),
            "-o" | "--output" => command.output = Some(value(&mut words)?),
            "--url" => command.url = Some(value(&mut words)?),
            // Options with a value that a request has no use for.
            "-w" | "--write-out" | "-x" | "--proxy" | "--cacert" | "--cert" | "--key" | "-T"
            | "--retry" | "-c" | "--cookie-jar" | "--resolve" | "-K" | "--config"
            | "--max-redirs" => {
                value(&mut words)?;
            }
            _ => {}
        }
    }
    Ok(command)
}

/// A `--data-urlencode` argument as `name=value` with the value escaped.
fn urlencode(argument: &str) -> String {
    let encode =
        |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    match argument.split_once('=') {
        Some(("", value)) => encode(value),
        Some((name, value)) => format!("{name}={}", encode(value)),
        None => encode(argument),
    }
}

/// The `Authorization` header for `-u user:password`.
fn credentials(user: &str, digest: bool) -> (String, String) {
    let (name, password) = user.split_once(':').unwrap_or((user, ""));
    let value =
        if digest && !password.contains(char::is_whitespace) && !name.contains(char::is_whitespace)
        {
            format!("Digest {name} {password}")
        } else if !password.contains(char::is_whitespace) && !name.contains(char::is_whitespace) {
            format!("Basic {name} {password}")
        } else {
            let encoded = base64::engine::general_purpose::STANDARD.encode(user);
            format!("Basic {encoded}")
        };
    ("Authorization".to_owned(), value)
}

/// A `-F` argument as the lines of a multipart part.
fn form_part(argument: &str) -> Vec<String> {
    let (name, value) = argument.split_once('=').unwrap_or((argument, ""));
    let mut disposition = format!("Content-Disposition: form-data; name=\"{name}\"");
    let mut kind = None;
    let mut content = value.to_owned();
    if let Some(file) = value.strip_prefix('@').or_else(|| value.strip_prefix('<')) {
        let mut pieces = file.split(';');
        let path = pieces.next().unwrap_or_default();
        for option in pieces {
            if let Some(media) = option.trim().strip_prefix("type=") {
                kind = Some(media.to_owned());
            }
        }
        if value.starts_with('@') {
            let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            disposition.push_str(&format!("; filename=\"{file_name}\""));
        }
        content = format!("< {path}");
    }
    let mut lines = vec![format!("--{BOUNDARY}"), disposition];
    lines.extend(kind.map(|kind| format!("Content-Type: {kind}")));
    lines.push(String::new());
    lines.push(content);
    lines
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case(name))
}

/// A cURL command as a `.http` request: its original text stays above it as a comment.
///
/// # Errors
///
/// Fails when a quote is not closed, an option misses its value, or the command has no URL.
pub fn to_http(text: &str) -> Result<String, String> {
    let mut command = parse(words(text)?)?;
    let mut url = command
        .url
        .take()
        .ok_or_else(|| t!("http.curl.no_url").into_owned())?;
    if !url.contains("://") && !url.starts_with("{{") {
        url = format!("http://{url}");
    }
    let mut data: Vec<String> = std::mem::take(&mut command.data)
        .into_iter()
        .map(|part| match part.strip_prefix('@') {
            Some(path) => format!("< {path}"),
            None => part,
        })
        .collect();
    data.extend(command.urlencode.iter().map(|argument| urlencode(argument)));
    let has_body = !data.is_empty() || !command.forms.is_empty();
    if command.get && !data.is_empty() {
        let query = data.join("&");
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&query);
        data.clear();
    }
    let method = command.method.take().unwrap_or_else(|| {
        if command.head {
            "HEAD"
        } else if has_body && !command.get {
            "POST"
        } else {
            "GET"
        }
        .to_owned()
    });
    let mut headers = command.headers;
    if let Some(user) = &command.user {
        headers.push(credentials(user, command.digest));
    }
    if command.json {
        if !has_header(&headers, "content-type") {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        if !has_header(&headers, "accept") {
            headers.push(("Accept".into(), "application/json".into()));
        }
    }
    let mut body_lines = Vec::new();
    if !command.forms.is_empty() {
        if !has_header(&headers, "content-type") {
            headers.push((
                "Content-Type".into(),
                format!("multipart/form-data; boundary={BOUNDARY}"),
            ));
        }
        for form in &command.forms {
            body_lines.extend(form_part(form));
        }
        body_lines.push(format!("--{BOUNDARY}--"));
    } else if !data.is_empty() {
        if !has_header(&headers, "content-type") {
            headers.push((
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ));
        }
        let form = headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("content-type") && body::is_urlencoded(value)
        });
        if form || data.len() == 1 {
            body_lines.push(data.join("&"));
        } else {
            body_lines.extend(data);
        }
    }
    let mut out: Vec<String> = Vec::new();
    let path =
        url::Url::parse(&url).map_or_else(|_| url.clone(), |parsed| parsed.path().to_owned());
    out.push(format!("### {method} {path}"));
    out.extend(
        text.trim()
            .lines()
            .map(|line| format!("# {}", line.trim_end())),
    );
    if !command.location {
        out.push("# @no-redirect".to_owned());
    }
    if let Some(seconds) = command.timeout {
        out.push(format!("# @timeout {seconds}"));
    }
    if let Some(seconds) = command.connect_timeout {
        out.push(format!("# @connection-timeout {seconds}"));
    }
    if command.insecure {
        out.push(
            t!("http.curl.insecure")
                .into_owned()
                .lines()
                .map(|line| format!("# {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    out.push(format!("{method} {url}"));
    out.extend(
        headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}")),
    );
    if !body_lines.is_empty() {
        out.push(String::new());
        out.extend(body_lines);
    }
    if let Some(output) = command.output {
        out.push(String::new());
        out.push(format!(">> {output}"));
    }
    out.push(String::new());
    Ok(out.join("\n"))
}

/// `text` in single quotes, for a shell.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The parts of a multipart body: name, file name and content.
fn multipart_parts(body: &[u8], boundary: &str) -> Vec<(String, Option<String>, String)> {
    let text = String::from_utf8_lossy(body);
    let delimiter = format!("--{boundary}");
    text.split(&delimiter)
        .filter_map(|part| {
            let part = part
                .strip_prefix("\r\n")
                .or_else(|| part.strip_prefix('\n'))?;
            let (head, content) = part
                .split_once("\r\n\r\n")
                .or_else(|| part.split_once("\n\n"))?;
            let disposition = head
                .lines()
                .find(|line| line.to_ascii_lowercase().starts_with("content-disposition"))?;
            let find = |key: &str| {
                let start = disposition.find(&format!("{key}=\""))? + key.len() + 2;
                let end = disposition[start..].find('"')? + start;
                Some(disposition[start..end].to_owned())
            };
            let content = content.trim_end_matches("\r\n").trim_end_matches('\n');
            Some((find("name")?, find("filename"), content.to_owned()))
        })
        .collect()
}

/// A request as a cURL command: `curl -X POST 'url' -H '…' --data-binary '…'`.
pub fn from_request(request: &Request) -> String {
    let mut parts: Vec<String> = vec!["curl".to_owned()];
    if !request.directives.no_redirect {
        parts.push("-L".to_owned());
    }
    if request.method != "GET" {
        parts.push(format!("-X {}", request.method));
    }
    parts.push(quote(&request.url));
    let mut multipart = None;
    for (name, value) in &request.headers {
        if name.eq_ignore_ascii_case("content-type")
            && let Some(boundary) = body::boundary(value)
        {
            multipart = Some(boundary);
            continue;
        }
        if name.eq_ignore_ascii_case("authorization")
            && let Some(encoded) = value.strip_prefix("Basic ")
            && let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded)
            && let Ok(pair) = String::from_utf8(decoded)
        {
            parts.push(format!("-u {}", quote(&pair)));
            continue;
        }
        parts.push(format!("-H {}", quote(&format!("{name}: {value}"))));
    }
    if let Some((user, password)) = &request.digest {
        parts.push(format!(
            "--digest -u {}",
            quote(&format!("{user}:{password}"))
        ));
    }
    if let Some(boundary) = multipart {
        for (name, file, content) in multipart_parts(&request.body, &boundary) {
            let value = match file {
                Some(file) => format!("{name}=@{file}"),
                None => format!("{name}={content}"),
            };
            parts.push(format!("-F {}", quote(&value)));
        }
    } else if !request.body.is_empty() {
        parts.push(format!("--data-binary {}", quote(&request.body_text())));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_post_with_json_becomes_a_request_and_keeps_the_original() {
        let command = "curl -X POST https://api.test/items \\\n  -H 'Content-Type: application/json' \\\n  -H \"Authorization: Bearer abc\" \\\n  -d '{\"name\": \"kern\"}' -L";
        let http = to_http(command).unwrap();
        assert_eq!(
            http,
            "### POST /items\n# curl -X POST https://api.test/items \\\n#   -H 'Content-Type: application/json' \\\n#   -H \"Authorization: Bearer abc\" \\\n#   -d '{\"name\": \"kern\"}' -L\nPOST https://api.test/items\nContent-Type: application/json\nAuthorization: Bearer abc\n\n{\"name\": \"kern\"}\n"
        );
    }

    #[test]
    fn data_without_a_method_is_a_form_post_and_redirects_are_off_without_l() {
        let http = to_http("curl https://a.test/login -d 'user=ada&pass=x y'").unwrap();
        assert!(
            http.contains("\n# @no-redirect\nPOST https://a.test/login\n"),
            "{http}"
        );
        assert!(
            http.contains("Content-Type: application/x-www-form-urlencoded"),
            "{http}"
        );
        assert!(http.ends_with("\n\nuser=ada&pass=x y\n"), "{http}");
    }

    #[test]
    fn authentication_options_become_authorization_headers() {
        let basic = to_http("curl -u ada:secret -L https://a.test/").unwrap();
        assert!(basic.contains("Authorization: Basic ada secret"), "{basic}");
        let digest = to_http("curl --digest -u ada:secret -L https://a.test/").unwrap();
        assert!(
            digest.contains("Authorization: Digest ada secret"),
            "{digest}"
        );
        let spaced = to_http("curl -u 'ada:two words' -L https://a.test/").unwrap();
        assert!(
            spaced.contains("Authorization: Basic YWRhOnR3byB3b3Jkcw=="),
            "{spaced}"
        );
    }

    #[test]
    fn form_fields_make_a_multipart_body_with_file_parts() {
        let http = to_http("curl -L -F 'title=Hello' -F 'upload=@./data/report.pdf;type=application/pdf' https://a.test/up").unwrap();
        assert!(http.contains("POST https://a.test/up\nContent-Type: multipart/form-data; boundary=NeruvikFormBoundary\n"), "{http}");
        assert!(
            http.contains(
                "--NeruvikFormBoundary\nContent-Disposition: form-data; name=\"title\"\n\nHello\n"
            ),
            "{http}"
        );
        assert!(http.contains("filename=\"report.pdf\"\nContent-Type: application/pdf\n\n< ./data/report.pdf\n--NeruvikFormBoundary--"), "{http}");
    }

    #[test]
    fn other_options_set_the_method_query_cookies_and_timeouts() {
        let http =
            to_http("curl -I -L -b 'a=1' -A tester -m 5 --connect-timeout 2 -k a.test/x").unwrap();
        assert!(
            http.contains("# @timeout 5\n# @connection-timeout 2\n"),
            "{http}"
        );
        assert!(
            http.contains("HEAD http://a.test/x\nCookie: a=1\nUser-Agent: tester\n"),
            "{http}"
        );
        let get =
            to_http("curl -G -L https://a.test/s -d q=1 --data-urlencode 'name=a b'").unwrap();
        assert!(get.contains("GET https://a.test/s?q=1&name=a+b\n"), "{get}");
        assert!(to_http("curl -L").is_err());
        assert!(to_http("curl 'https://a.test").is_err());
    }

    #[test]
    fn only_text_that_starts_with_the_word_curl_is_a_command() {
        assert!(looks_like_curl("  curl https://a.test"));
        assert!(!looks_like_curl("curling is fun"));
        assert!(!looks_like_curl("GET https://a.test"));
    }

    #[test]
    fn a_request_is_copied_as_a_curl_command() {
        let request = Request {
            method: "POST".into(),
            url: "https://a.test/it'ems".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Basic YWRhOnNlY3JldA==".into()),
            ],
            body: b"{\"a\": 1}".to_vec(),
            ..Request::default()
        };
        assert_eq!(
            from_request(&request),
            "curl -L -X POST 'https://a.test/it'\\''ems' -H 'Content-Type: application/json' -u 'ada:secret' --data-binary '{\"a\": 1}'"
        );
        let upload = Request {
            method: "POST".into(),
            url: "https://a.test/up".into(),
            headers: vec![("Content-Type".into(), "multipart/form-data; boundary=B".into())],
            body: b"--B\r\nContent-Disposition: form-data; name=\"t\"\r\n\r\nHello\r\n--B\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.txt\"\r\n\r\ncontent\r\n--B--\r\n".to_vec(),
            directives: super::super::syntax::Directives {
                no_redirect: true,
                ..Default::default()
            },
            ..Request::default()
        };
        assert_eq!(
            from_request(&upload),
            "curl -X POST 'https://a.test/up' -F 't=Hello' -F 'f=@a.txt'"
        );
        let digest = Request {
            method: "GET".into(),
            url: "https://a.test/".into(),
            digest: Some(("ada".into(), "pw".into())),
            ..Request::default()
        };
        assert_eq!(
            from_request(&digest),
            "curl -L 'https://a.test/' --digest -u 'ada:pw'"
        );
    }
}
