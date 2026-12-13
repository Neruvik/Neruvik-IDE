//! Bodies of the form types: `multipart/form-data` and `application/x-www-form-urlencoded`.
//!
//! A `.http` file keeps a multipart body as text with LF line ends; on the wire the parts
//! are separated by CRLF, and a part can take its content from a file (`< ./file`).
//! Nothing here touches the editor or the network.

use std::path::Path;

/// The boundary of a `multipart/form-data` content type, when it is one.
pub(super) fn boundary(content_type: &str) -> Option<String> {
    let mut parts = content_type.split(';');
    let kind = parts.next()?.trim();
    if !kind.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    parts.find_map(|parameter| {
        let (name, value) = parameter.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("boundary")
            .then(|| value.trim().trim_matches('"').to_owned())
            .filter(|value| !value.is_empty())
    })
}

/// Whether the content type is `application/x-www-form-urlencoded`.
pub(super) fn is_urlencoded(content_type: &str) -> bool {
    content_type.split(';').next().is_some_and(|kind| {
        kind.trim()
            .eq_ignore_ascii_case("application/x-www-form-urlencoded")
    })
}

fn hex(byte: u8) -> u8 {
    b"0123456789ABCDEF"[usize::from(byte & 0x0f)]
}

/// Percent-encodes `text`: unreserved characters stay, a space becomes `+`, and a valid
/// `%XX` sequence that is already there is kept, so a value is never encoded twice.
fn encode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let escaped = byte == b'%'
            && bytes.get(at + 1).is_some_and(u8::is_ascii_hexdigit)
            && bytes.get(at + 2).is_some_and(u8::is_ascii_hexdigit);
        if escaped {
            out.push_str(&text[at..at + 3]);
            at += 3;
            continue;
        }
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(char::from(hex(byte >> 4)));
                out.push(char::from(hex(byte)));
            }
        }
        at += 1;
    }
    out
}

/// `name=value` pairs written on one or several lines, joined by `&` and with the reserved
/// characters of each name and value escaped.
pub(super) fn urlencoded(lines: &[String]) -> String {
    let joined: String = lines.iter().map(|line| line.trim()).collect();
    joined
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => format!("{}={}", encode(name), encode(value)),
            None => encode(pair),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The file reads a part can ask for: the path and whether variables are filled in.
pub(super) type ReadFile<'a> = dyn FnMut(&str, bool) -> Result<Vec<u8>, String> + 'a;

/// What a part says about its content: `< path` reads the file, `<@ path` reads it and
/// fills in the variables.
fn file_reference(content: &[String]) -> Option<(&str, bool)> {
    let [only] = content else {
        return None;
    };
    let only = only.trim();
    if let Some(path) = only.strip_prefix("<@") {
        return Some((path.trim(), true)).filter(|(path, _)| !path.is_empty());
    }
    only.strip_prefix('<')
        .map(str::trim)
        .filter(|path| !path.is_empty() && !path.starts_with('{'))
        .map(|path| (path, false))
}

/// The media type that goes with a file name, for a file part that names none.
fn media_type(path: &str) -> &'static str {
    let extension = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("json") => "application/json",
        Some("txt" | "log") => "text/plain",
        Some("xml") => "application/xml",
        Some("html" | "htm") => "text/html",
        Some("csv") => "text/csv",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

struct Part {
    headers: Vec<String>,
    content: Vec<String>,
}

fn parts(lines: &[String], boundary: &str) -> Vec<Part> {
    let open = format!("--{boundary}");
    let close = format!("--{boundary}--");
    let mut found: Vec<Part> = Vec::new();
    let mut in_headers = false;
    for line in lines {
        let trimmed = line.trim_end();
        if trimmed == close || trimmed == open {
            found.push(Part {
                headers: Vec::new(),
                content: Vec::new(),
            });
            in_headers = trimmed == open;
            if trimmed == close {
                break;
            }
            continue;
        }
        let Some(part) = found.last_mut() else {
            continue;
        };
        if in_headers {
            if trimmed.trim().is_empty() {
                in_headers = false;
            } else {
                part.headers.push(trimmed.trim().to_owned());
            }
        } else {
            part.content.push(line.clone());
        }
    }
    // A closing delimiter starts an empty "part" that is dropped.
    found.retain(|part| !part.headers.is_empty());
    found
}

/// The multipart body for `lines`, the body lines of the request with the variables filled in.
///
/// # Errors
///
/// Fails when a part reads a file that cannot be read.
pub(super) fn multipart(
    lines: &[String],
    boundary: &str,
    read: &mut ReadFile<'_>,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for part in parts(lines, boundary) {
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        let mut content = part.content.clone();
        while content.last().is_some_and(|line| line.trim().is_empty()) {
            content.pop();
        }
        let file = file_reference(&content);
        let has_type = part
            .headers
            .iter()
            .any(|header| header.to_ascii_lowercase().starts_with("content-type:"));
        for header in &part.headers {
            out.extend_from_slice(header.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        if let (Some((path, _)), false) = (file, has_type) {
            out.extend_from_slice(format!("Content-Type: {}\r\n", media_type(path)).as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        match file {
            Some((path, fill)) => out.extend(read(path, fill)?),
            None => out.extend_from_slice(content.join("\r\n").as_bytes()),
        }
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn the_boundary_comes_from_the_content_type() {
        let kind = "multipart/form-data; boundary=WebAppBoundary";
        assert_eq!(boundary(kind).as_deref(), Some("WebAppBoundary"));
        assert_eq!(
            boundary("Multipart/Form-Data;charset=x; boundary=\"a b\"").as_deref(),
            Some("a b")
        );
        assert_eq!(boundary("multipart/form-data"), None);
        assert_eq!(boundary("application/json"), None);
        assert!(is_urlencoded(
            "application/x-www-form-urlencoded; charset=utf-8"
        ));
    }

    #[test]
    fn reserved_characters_are_escaped_once() {
        let body = urlencoded(&lines(
            "name=Ada Lovelace&q=a&b=c\n  &mail=a+b@x.test&done=100%25&bad=5%",
        ));
        assert_eq!(
            body,
            "name=Ada+Lovelace&q=a&b=c&mail=a%2Bb%40x.test&done=100%25&bad=5%25"
        );
        assert_eq!(urlencoded(&lines("a=ł")), "a=%C5%82");
        assert_eq!(urlencoded(&[]), "");
    }

    #[test]
    fn text_parts_and_file_parts_use_crlf_on_the_wire() {
        let text = "--B\nContent-Disposition: form-data; name=\"title\"\n\nHello\n--B\nContent-Disposition: form-data; name=\"upload\"; filename=\"data.json\"\n\n< ./data.json\n--B--\n";
        let mut read = |path: &str, fill: bool| {
            assert_eq!((path, fill), ("./data.json", false));
            Ok(b"{\"a\":1}".to_vec())
        };
        let body = multipart(&lines(text), "B", &mut read).unwrap();
        let body = String::from_utf8(body).unwrap();
        assert_eq!(
            body,
            "--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nHello\r\n--B\r\nContent-Disposition: form-data; name=\"upload\"; filename=\"data.json\"\r\nContent-Type: application/json\r\n\r\n{\"a\":1}\r\n--B--\r\n"
        );
    }

    #[test]
    fn a_missing_closing_boundary_is_added_and_a_failing_file_is_reported() {
        let text = "--B\nContent-Disposition: form-data; name=\"a\"\n\n1\n";
        let mut read = |_: &str, _: bool| Err("nope".to_owned());
        let body = multipart(&lines(text), "B", &mut read).unwrap();
        assert!(String::from_utf8_lossy(&body).ends_with("1\r\n--B--\r\n"));
        let text = "--B\nContent-Disposition: form-data; name=\"a\"\n\n<@ ./x.txt\n--B--\n";
        assert_eq!(multipart(&lines(text), "B", &mut read), Err("nope".into()));
    }
}
