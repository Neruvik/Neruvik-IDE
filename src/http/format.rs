//! Formatting of `.http` files and of the bodies they receive.

use super::syntax::{METHODS, request_line, variable};
use serde_json::Value;

/// A JSON or XML body indented, anything else as it came. Only the view is indented: the saved
/// file keeps the bytes that were received.
pub(super) fn pretty_body(text: &str, content_type: Option<&str>) -> String {
    let kind = super::body_file::media_type(content_type);
    if kind.ends_with("xml") && !kind.contains("html") {
        return pretty_xml(text).unwrap_or_else(|| text.to_owned());
    }
    let json = content_type.is_none_or(|kind| kind.contains("json") || kind.contains("text/plain"));
    json.then(|| serde_json::from_str::<Value>(text).ok())
        .flatten()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or_else(|| text.to_owned())
}

/// A piece of an XML document.
enum Piece<'a> {
    Open(&'a str),
    Close(&'a str),
    /// A declaration, a comment, a CDATA section or an element that closes itself.
    Whole(&'a str),
    Text(&'a str),
}

/// Cuts an XML document into tags and text; none when a tag is not closed.
fn xml_pieces(text: &str) -> Option<Vec<Piece<'_>>> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(tag) = rest.strip_prefix('<') {
            let end = if tag.starts_with("!--") {
                rest.find("-->")? + 3
            } else if tag.starts_with("![CDATA[") {
                rest.find("]]>")? + 3
            } else {
                rest.find('>')? + 1
            };
            let (piece, tail) = rest.split_at(end);
            pieces.push(if piece.starts_with("</") {
                Piece::Close(piece)
            } else if piece.starts_with("<?") || piece.starts_with("<!") || piece.ends_with("/>") {
                Piece::Whole(piece)
            } else {
                Piece::Open(piece)
            });
            rest = tail;
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let (piece, tail) = rest.split_at(end);
            if !piece.trim().is_empty() {
                pieces.push(Piece::Text(piece.trim()));
            }
            rest = tail;
        }
    }
    Some(pieces)
}

/// An XML document with one tag to a line and two spaces for each level. A document that is
/// already laid out in lines, or is not well balanced, is left as it is.
fn pretty_xml(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.starts_with('<') || text.lines().count() > 3 {
        return None;
    }
    let pieces = xml_pieces(text)?;
    let (mut out, mut depth, mut at) = (String::new(), 0_usize, 0);
    let mut line = |depth: usize, parts: &[&str]| {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(depth));
        for part in parts {
            out.push_str(part);
        }
    };
    while let Some(piece) = pieces.get(at) {
        match piece {
            Piece::Open(open) => match (pieces.get(at + 1), pieces.get(at + 2)) {
                (Some(Piece::Text(inner)), Some(Piece::Close(close))) => {
                    line(depth, &[open, inner, close]);
                    at += 2;
                }
                (Some(Piece::Close(close)), _) => {
                    line(depth, &[open, close]);
                    at += 1;
                }
                _ => {
                    line(depth, &[open]);
                    depth += 1;
                }
            },
            Piece::Close(close) => {
                depth = depth.checked_sub(1)?;
                line(depth, &[close]);
            }
            Piece::Whole(tag) | Piece::Text(tag) => line(depth, &[tag]),
        }
        at += 1;
    }
    (depth == 0).then_some(out)
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Head,
    Headers,
    Body,
}

/// A request line with single spaces and an upper-case known method.
fn request_text(line: &str) -> String {
    let mut words = super::syntax::words(line);
    let first = words.next().unwrap_or_default();
    let upper = first.to_ascii_uppercase();
    let first = if METHODS.contains(&upper.as_str()) {
        upper
    } else {
        first.to_owned()
    };
    std::iter::once(first)
        .chain(words.map(str::to_owned))
        .collect::<Vec<_>>()
        .join(" ")
}

fn header_text(line: &str) -> String {
    match line.split_once(':') {
        Some((name, value))
            if !name.trim().is_empty() && !name.trim().contains(char::is_whitespace) =>
        {
            if value.trim().is_empty() {
                format!("{}:", name.trim())
            } else {
                format!("{}: {}", name.trim(), value.trim())
            }
        }
        _ => line.trim().to_owned(),
    }
}

fn variable_text(line: &str) -> String {
    variable(line).map_or_else(
        || line.trim().to_owned(),
        |(name, value)| format!("@{name} = {value}"),
    )
}

/// A line of a multipart body: the boundary lines and the headers of a part are laid out
/// like the headers of a request, the content of a part stays as written.
fn multipart_line(trimmed: &str, raw: &str, boundary: &str, in_headers: &mut bool) -> String {
    if trimmed == format!("--{boundary}") {
        *in_headers = true;
        return trimmed.to_owned();
    }
    if trimmed == format!("--{boundary}--") {
        *in_headers = false;
        return trimmed.to_owned();
    }
    if *in_headers {
        if trimmed.is_empty() {
            *in_headers = false;
            return String::new();
        }
        return header_text(trimmed);
    }
    raw.to_owned()
}

/// Formats a whole `.http` file: one blank line between requests and between the head
/// of a request and its body, `Name: value` headers, indented URL continuations and no
/// trailing spaces. Bodies are left as written. Formatting twice changes nothing more.
pub fn format_document(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut part = Part::Head;
    let mut pending_blank = false;
    // The boundary of a multipart body, and whether the lines are the headers of a part.
    let mut multipart: Option<(String, bool)> = None;
    let blank_ok = |out: &[String]| {
        out.last()
            .is_some_and(|last| !last.is_empty() && !last.starts_with("###"))
    };
    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("###") {
            while out.last().is_some_and(String::is_empty) {
                out.pop();
            }
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(format!("### {}", name.trim()).trim_end().to_owned());
            part = Part::Head;
            pending_blank = false;
            multipart = None;
            continue;
        }
        match part {
            Part::Head => {
                if trimmed.is_empty() {
                    if blank_ok(&out) {
                        out.push(String::new());
                    }
                } else if super::syntax::is_comment(trimmed) {
                    out.push(trimmed.to_owned());
                } else if variable(trimmed).is_some() {
                    out.push(variable_text(trimmed));
                } else if request_line(trimmed).is_some() {
                    out.push(request_text(trimmed));
                    part = Part::Headers;
                } else {
                    out.push(line.to_owned());
                }
            }
            Part::Headers => {
                if trimmed.is_empty() {
                    part = Part::Body;
                    pending_blank = true;
                } else if raw.starts_with([' ', '\t']) && trimmed.starts_with(['?', '&', '/']) {
                    out.push(format!("  {trimmed}"));
                } else if super::syntax::is_comment(trimmed)
                    || trimmed.starts_with('>')
                    || trimmed.starts_with('<')
                {
                    out.push(trimmed.to_owned());
                } else {
                    let text = header_text(trimmed);
                    if let Some(("content-type", value)) = text
                        .split_once(": ")
                        .map(|(name, value)| (name.to_ascii_lowercase(), value))
                        .as_ref()
                        .map(|(name, value)| (name.as_str(), *value))
                        && let Some(boundary) = super::body::boundary(value)
                    {
                        multipart = Some((boundary, false));
                    }
                    out.push(text);
                }
            }
            Part::Body if multipart.is_some() => {
                if trimmed.is_empty() && pending_blank {
                    continue;
                }
                if pending_blank {
                    out.push(String::new());
                    pending_blank = false;
                }
                if let Some((boundary, headers)) = &mut multipart {
                    out.push(multipart_line(trimmed, line, boundary, headers));
                }
            }
            Part::Body => {
                if trimmed.is_empty() && pending_blank {
                    continue;
                }
                if pending_blank {
                    out.push(String::new());
                    pending_blank = false;
                }
                out.push(line.to_owned());
            }
        }
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    if out.is_empty() {
        return String::new();
    }
    out.push(String::new());
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESSY: &str = "@host   =   http://a.test  \n\n\n###   Create\n\npost   {{host}}/items   HTTP/1.1  \ncontent-type:application/json\nAccept :  */*\n    ?limit=2\n\n\n\n{\"a\":   1}  \n\n{\"b\": 2}\n\n\n\n### Other\nGET {{host}}/x\n\n\n";

    #[test]
    fn a_messy_file_gets_a_consistent_layout() {
        let formatted = format_document(MESSY);
        let expected = "@host = http://a.test\n\n### Create\nPOST {{host}}/items HTTP/1.1\ncontent-type: application/json\nAccept: */*\n  ?limit=2\n\n{\"a\":   1}\n\n{\"b\": 2}\n\n### Other\nGET {{host}}/x\n";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn a_graphql_request_keeps_its_query_and_variables() {
        let text = "graphql {{host}}/graphql\nauthorization:  Bearer t\n\nquery P($id: ID!) {\n  project(id: $id) {\n    name\n  }\n}\n\n{ \"id\": \"42\" }\n";
        let expected = "GRAPHQL {{host}}/graphql\nauthorization: Bearer t\n\nquery P($id: ID!) {\n  project(id: $id) {\n    name\n  }\n}\n\n{ \"id\": \"42\" }\n";
        assert_eq!(format_document(text), expected);
        assert_eq!(format_document(expected), expected);
    }

    #[test]
    fn formatting_twice_changes_nothing() {
        let once = format_document(MESSY);
        assert_eq!(format_document(&once), once);
        let plain = "GET http://a.test\n";
        assert_eq!(format_document(plain), plain);
        assert_eq!(format_document(""), "");
        assert_eq!(format_document("\n\n"), "");
    }

    #[test]
    fn multipart_parts_are_laid_out_like_headers() {
        let text = "POST http://a.test/up\nContent-Type: multipart/form-data; boundary=B\n\n--B  \ncontent-disposition:form-data; name=\"a\"\n\n  keep   me  \n--B\nContent-Disposition: form-data; name=\"f\"; filename=\"x.json\"\nContent-Type:application/json\n\n< ./x.json\n--B--\n";
        let expected = "POST http://a.test/up\nContent-Type: multipart/form-data; boundary=B\n\n--B\ncontent-disposition: form-data; name=\"a\"\n\n  keep   me\n--B\nContent-Disposition: form-data; name=\"f\"; filename=\"x.json\"\nContent-Type: application/json\n\n< ./x.json\n--B--\n";
        assert_eq!(format_document(text), expected);
        assert_eq!(format_document(expected), expected);
    }

    #[test]
    fn spaces_inside_variables_are_kept() {
        let text = "get  {{host}}/a?id={{$random.integer(1, 100)}}\n";
        assert_eq!(
            format_document(text),
            "GET {{host}}/a?id={{$random.integer(1, 100)}}\n"
        );
    }

    #[test]
    fn comments_and_directives_stay_above_their_request() {
        let text = "### A\n  # @no-redirect\n//  note\nGET http://a.test\n";
        assert_eq!(
            format_document(text),
            "### A\n# @no-redirect\n//  note\nGET http://a.test\n"
        );
    }

    #[test]
    fn bodies_are_indented_only_when_they_are_json() {
        assert_eq!(
            pretty_body("{\"a\":1}", Some("application/json")),
            "{\n  \"a\": 1\n}"
        );
        assert_eq!(pretty_body("<a/>", Some("text/xml")), "<a/>");
        assert_eq!(pretty_body("not json", None), "not json");
    }

    #[test]
    fn a_websocket_request_keeps_its_messages_and_formats_once() {
        let text = "websocket   {{host}}/chat  \nauthorization:Bearer t\n\n\n{\"type\":  \"hello\"}  \n=== wait-for-server\n{\"type\": \"join\"}\n===\nbye\n";
        let expected = "WEBSOCKET {{host}}/chat\nauthorization: Bearer t\n\n{\"type\":  \"hello\"}\n=== wait-for-server\n{\"type\": \"join\"}\n===\nbye\n";
        let formatted = format_document(text);
        assert_eq!(formatted, expected);
        assert_eq!(format_document(&formatted), formatted);
    }

    #[test]
    fn xml_is_indented_for_the_view_and_a_laid_out_document_is_left_alone() {
        let kind = Some("application/xml; charset=utf-8");
        let text = r#"<?xml version="1.0"?><a><b id="1">x</b><c/><d><e></e></d><!-- n --></a>"#;
        assert_eq!(
            pretty_body(text, kind),
            "<?xml version=\"1.0\"?>\n<a>\n  <b id=\"1\">x</b>\n  <c/>\n  <d>\n    <e></e>\n  </d>\n  <!-- n -->\n</a>"
        );
        let laid_out = "<a>\n  <b/>\n  <c/>\n  <d/>\n</a>";
        assert_eq!(pretty_body(laid_out, kind), laid_out);
        // Not balanced, not XML, and HTML are untouched.
        assert_eq!(pretty_body("<a><b></a>", kind), "<a><b></a>");
        assert_eq!(pretty_body("<a><b/></a>", Some("text/html")), "<a><b/></a>");
    }
}
