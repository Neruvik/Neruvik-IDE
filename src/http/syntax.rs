//! Splits a `.http` file into requests: their names, directives, headers and bodies.
//!
//! Nothing here touches the editor or the network, so the module can move into a plugin.

use super::capture::Capture;
use std::{collections::BTreeMap, time::Duration};

/// Methods that are recognised without looking at what follows them.
pub(super) const METHODS: [&str; 9] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "QUERY", "TRACE",
];

/// A request found in a file, for the list in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub name: String,
    pub method: String,
    pub target: String,
    /// The line of the request line, counted from zero.
    pub line: usize,
    /// The place of the request among the requests of the file, from one.
    pub index: usize,
}

/// Settings written as `# @name` comments right above a request line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Directives {
    /// `# @no-redirect`: return a 3xx response instead of following it.
    pub no_redirect: bool,
    /// `# @no-log`: keep the request out of the history.
    pub no_log: bool,
    /// `# @no-cookie-jar`: do not keep the cookies this request receives.
    pub no_cookie_jar: bool,
    /// `# @timeout`: how long to wait for the response.
    pub timeout: Option<Duration>,
    /// `# @connection-timeout`: how long to wait for the connection.
    pub connection_timeout: Option<Duration>,
}

/// Where `>>` and `>>!` put the response body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Save {
    /// `>> path`: a numeric suffix keeps an existing file.
    Keep(String),
    /// `>>! path`: an existing file is overwritten.
    Overwrite(String),
}

/// A request with its variables resolved, ready to send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub directives: Directives,
    pub save: Option<Save>,
    /// `# @capture` directives: what to keep from the response.
    pub captures: Vec<Capture>,
    /// Values filled in from private sources or responses, which the history must not keep.
    pub masked: Vec<String>,
    /// The user and password of `Authorization: Digest user password`; the header itself is
    /// built once the server has sent its challenge.
    pub digest: Option<(String, String)>,
    /// Where the request was written, for the history.
    pub origin: Origin,
}

/// The file, line and environment a request came from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Origin {
    /// The `.http` file, relative to the project.
    pub file: String,
    /// The line of the request line, counted from zero.
    pub line: usize,
    pub name: String,
    pub environment: Option<String>,
}

impl Request {
    /// The body as text; bytes that are not UTF-8 become replacement characters.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub(super) struct Block<'a> {
    pub(super) name: String,
    pub(super) start: usize,
    pub(super) lines: Vec<(usize, &'a str)>,
}

pub(super) fn is_comment(line: &str) -> bool {
    let line = line.trim_start();
    (line.starts_with('#') && !line.starts_with("###")) || line.starts_with("//")
}

pub(super) fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut blocks = vec![Block {
        name: String::new(),
        start: 0,
        lines: Vec::new(),
    }];
    for (number, line) in text.lines().enumerate() {
        if let Some(name) = line.trim_start().strip_prefix("###") {
            blocks.push(Block {
                name: name.trim().to_owned(),
                start: number,
                lines: Vec::new(),
            });
        } else if let Some(block) = blocks.last_mut() {
            if let Some(name) = directive(line, "name") {
                block.name = name.trim_start_matches('=').trim().to_owned();
            }
            block.lines.push((number, line));
        }
    }
    blocks
}

/// The text after `# @name` (or `// @name`) when the line is that directive.
pub(super) fn directive<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let rest = line.trim_start();
    let rest = rest.strip_prefix('#').or_else(|| rest.strip_prefix("//"))?;
    let rest = rest.trim_start().strip_prefix('@')?.strip_prefix(name)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace) || rest.starts_with('='))
        .then_some(rest.trim())
}

/// `30`, `500 ms`, `2 m`: seconds unless a unit follows.
fn duration(value: &str) -> Option<Duration> {
    let mut parts = value.split_whitespace();
    let number: f64 = parts.next()?.parse().ok()?;
    let seconds = match parts.next().unwrap_or("s") {
        "ms" => number / 1000.0,
        "s" => number,
        "m" => number * 60.0,
        _ => return None,
    };
    (parts.next().is_none() && seconds.is_finite() && seconds >= 0.0)
        .then(|| Duration::from_secs_f64(seconds))
}

fn read_directive(line: &str, directives: &mut Directives) {
    if directive(line, "no-redirect").is_some() {
        directives.no_redirect = true;
    } else if directive(line, "no-log").is_some() {
        directives.no_log = true;
    } else if directive(line, "no-cookie-jar").is_some() {
        directives.no_cookie_jar = true;
    } else if let Some(value) = directive(line, "connection-timeout") {
        directives.connection_timeout = duration(value);
    } else if let Some(value) = directive(line, "timeout") {
        directives.timeout = duration(value);
    }
}

pub(super) fn variable(line: &str) -> Option<(String, String)> {
    let (name, value) = line.trim().strip_prefix('@')?.split_once('=')?;
    let name = name.trim();
    (!name.is_empty() && !name.contains(char::is_whitespace))
        .then(|| (name.to_owned(), value.trim().to_owned()))
}

fn looks_like_target(token: &str) -> bool {
    token.starts_with("http://")
        || token.starts_with("https://")
        || token.starts_with("{{")
        || token.starts_with('/')
}

/// The words of a line, where spaces inside `{{ … }}` do not split a word, so that
/// `{{$random.integer(1, 9)}}` stays in one piece.
pub(super) fn words(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let (mut depth, mut end) = (0_usize, rest.len());
        let bytes = rest.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at..].starts_with(b"{{") {
                depth += 1;
                at += 2;
            } else if bytes[at..].starts_with(b"}}") && depth > 0 {
                depth -= 1;
                at += 2;
            } else if depth == 0 && bytes[at].is_ascii_whitespace() {
                end = at;
                break;
            } else {
                at += 1;
            }
        }
        let (word, tail) = rest.split_at(end);
        rest = tail;
        Some(word)
    })
}

/// The method and target of a request line; a lone URL is a GET.
pub(super) fn request_line(line: &str) -> Option<(String, String)> {
    let mut parts = words(line);
    let first = parts.next()?;
    let upper = first.to_ascii_uppercase();
    if METHODS.contains(&upper.as_str()) {
        return Some((upper, parts.next()?.to_owned()));
    }
    if looks_like_target(first) {
        return Some(("GET".into(), first.to_owned()));
    }
    // A custom method: capital letters, followed by something that is a target.
    let custom = first.len() >= 3 && first.bytes().all(|byte| byte.is_ascii_uppercase());
    let target = parts.next().filter(|target| looks_like_target(target))?;
    custom.then(|| (first.to_owned(), target.to_owned()))
}

/// A line that starts a script, which Neruvik does not run.
fn is_script(line: &str) -> bool {
    let line = line.trim();
    line.strip_prefix("< {%").is_some()
        || line.strip_prefix("> {%").is_some()
        || line.strip_prefix("> ").is_some_and(|path| {
            !path.contains(char::is_whitespace)
                && std::path::Path::new(path)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("js"))
        })
}

pub(super) struct Parts {
    pub(super) line: usize,
    pub(super) method: String,
    pub(super) target: String,
    pub(super) headers: Vec<String>,
    pub(super) body: Vec<String>,
    pub(super) directives: Directives,
    pub(super) save: Option<Save>,
    /// What each `# @capture` line says, or why it cannot be used.
    pub(super) captures: Vec<Result<Capture, String>>,
    /// The path of `< path`, when the whole body is read from a file.
    pub(super) body_file: Option<String>,
    pub(super) script: bool,
    /// `# @foreach name in list`: what follows the directive.
    pub(super) foreach: Option<String>,
}

pub(super) fn split(block: &Block<'_>) -> Option<Parts> {
    let mut directives = Directives::default();
    let mut script = false;
    let mut captures = Vec::new();
    let mut foreach = None;
    let mut lines = block.lines.iter();
    let (number, first) = loop {
        let &(number, line) = lines.next()?;
        if line.trim().is_empty() || variable(line).is_some() || super::plan::is_statement(line) {
            continue;
        }
        if is_comment(line) {
            read_directive(line, &mut directives);
            if let Some(text) = directive(line, "foreach") {
                foreach = Some(text.to_owned());
            }
            if let Some(text) = directive(line, "capture") {
                captures.push(Capture::parse(text));
            }
            continue;
        }
        script |= is_script(line);
        break (number, line);
    };
    let (method, mut target) = request_line(first)?;
    let mut headers = Vec::new();
    let mut body = Vec::new();
    let mut save = None;
    let mut in_body = false;
    for &(_, line) in lines {
        let trimmed = line.trim();
        if in_body {
            if let Some(path) = trimmed.strip_prefix(">>!") {
                save = Some(Save::Overwrite(path.trim().to_owned()));
            } else if let Some(path) = trimmed.strip_prefix(">>") {
                save = Some(Save::Keep(path.trim().to_owned()));
            } else if is_script(line) {
                script = true;
            } else {
                body.push(line.to_owned());
            }
        } else if trimmed.is_empty() {
            in_body = true;
        } else if line.starts_with([' ', '\t']) && trimmed.starts_with(['?', '&', '/']) {
            if headers.is_empty() {
                target.push_str(trimmed);
            }
        } else if is_script(line) {
            script = true;
        } else if let Some(path) = trimmed.strip_prefix(">>!") {
            save = Some(Save::Overwrite(path.trim().to_owned()));
        } else if let Some(path) = trimmed.strip_prefix(">>") {
            save = Some(Save::Keep(path.trim().to_owned()));
        } else if !is_comment(line) {
            headers.push(line.to_owned());
        }
    }
    while body.last().is_some_and(|line| line.trim().is_empty()) {
        body.pop();
    }
    let body_file = match body.as_slice() {
        [only] => only
            .trim()
            .strip_prefix("< ")
            .map(str::trim)
            .filter(|path| !path.is_empty() && !path.starts_with("{%"))
            .map(str::to_owned),
        _ => None,
    };
    Some(Parts {
        line: number,
        method,
        target,
        headers,
        body,
        directives,
        save,
        captures,
        body_file,
        script,
        foreach,
    })
}

/// The requests of a file, in order.
pub fn summaries(text: &str) -> Vec<Summary> {
    blocks(text)
        .iter()
        .filter_map(|block| split(block).map(|parts| (block, parts)))
        .enumerate()
        .map(|(index, (block, parts))| Summary {
            name: if block.name.is_empty() {
                parts.target.clone()
            } else {
                block.name.clone()
            },
            method: parts.method,
            target: parts.target,
            line: parts.line,
            index: index + 1,
        })
        .collect()
}

/// The lines (from zero) of every request line in a file.
pub fn request_lines(text: &str) -> Vec<usize> {
    blocks(text)
        .iter()
        .filter_map(|block| split(block).map(|parts| parts.line))
        .collect()
}

/// The `@name = value` definitions of a file.
pub fn variables(text: &str) -> BTreeMap<String, String> {
    text.lines().filter_map(variable).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_read_methods_urls_and_continuation_lines() {
        let text =
            "QUERY https://x.test/search\n  ?q=1\n  &page=2\nContent-Type: text/plain\n\nbody\n";
        let parts = split(&blocks(text)[0]).expect("a request");
        assert_eq!(parts.method, "QUERY");
        assert_eq!(parts.target, "https://x.test/search?q=1&page=2");
        assert_eq!(parts.headers, ["Content-Type: text/plain"]);
        assert_eq!(parts.body, ["body"]);
        let spaced = request_line("GET {{host}}/a?id={{$random.integer(1, 100)}} HTTP/1.1");
        assert_eq!(
            spaced,
            Some((
                "GET".into(),
                "{{host}}/a?id={{$random.integer(1, 100)}}".into()
            ))
        );
        let custom = request_line("PURGE https://x.test/a HTTP/1.1");
        assert_eq!(custom, Some(("PURGE".into(), "https://x.test/a".into())));
        assert_eq!(request_line("Hello there"), None);
    }

    #[test]
    fn directives_set_redirects_logging_and_timeouts() {
        let text = "# @no-redirect\n# @no-log\n# @timeout 600\n# @connection-timeout 2 m\nGET http://a.test\n";
        let directives = split(&blocks(text)[0]).expect("a request").directives;
        assert!(directives.no_redirect && directives.no_log);
        assert_eq!(directives.timeout, Some(Duration::from_secs(600)));
        assert_eq!(
            directives.connection_timeout,
            Some(Duration::from_secs(120))
        );
        assert_eq!(duration("1500 ms"), Some(Duration::from_millis(1500)));
        assert_eq!(duration("soon"), None);
    }

    #[test]
    fn body_files_and_response_targets_are_not_part_of_the_body() {
        let text = "POST http://a.test\n\n< ./input.json\n\n>>! out/result.json\n";
        let parts = split(&blocks(text)[0]).expect("a request");
        assert_eq!(parts.body_file.as_deref(), Some("./input.json"));
        assert_eq!(parts.save, Some(Save::Overwrite("out/result.json".into())));
        let keep = split(&blocks("GET http://a.test\n\n>> out.json\n")[0]).expect("a request");
        assert_eq!(keep.save, Some(Save::Keep("out.json".into())));
        let script = split(&blocks("GET http://a.test\n\n> {% client.log(1) %}\n")[0]);
        assert!(script.is_some_and(|parts| parts.script));
    }

    #[test]
    fn names_come_from_separators_and_the_name_directive() {
        let text = "### First\nGET http://a.test\n\n###\n# @name = second\nGET http://b.test\n";
        let names: Vec<_> = summaries(text)
            .into_iter()
            .map(|s| (s.name, s.index))
            .collect();
        assert_eq!(names, [("First".to_owned(), 1), ("second".to_owned(), 2)]);
        assert_eq!(request_lines(text), [1, 5]);
    }
}
