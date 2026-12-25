//! What was sent: the request behind the response in the dock, with its private values masked
//! as in the history. It is kept apart from the history because a request that keeps no entry
//! (`# @no-log`) or got no response has one too.

use super::{
    format::pretty_body,
    har,
    syntax::{Origin, Protocol, Request},
};

/// The most of a body that is kept to be shown, in bytes and in lines.
const MAX_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 1000;

/// How much of a body is read to show [`MAX_BYTES`] of it once the private values are masked.
const MAX_READ: usize = 4 * MAX_BYTES;

/// A request as it was sent, ready to be shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    pub origin: Origin,
    pub protocol: Protocol,
    pub method: String,
    pub url: String,
    /// The headers of the file, and the `Cookie` header with what the cookie jar added.
    pub headers: Vec<(String, String)>,
    /// The body, laid out as its content type says.
    pub body: String,
    /// The body is longer than what is kept of it.
    pub body_cut: bool,
}

impl Sent {
    /// `cookie` is the `Cookie` header that was sent, and `also` are values to mask besides
    /// those of the request.
    pub fn new(request: &Request, cookie: Option<&str>, also: &[String]) -> Self {
        let secrets = har::secrets_of(request, also);
        let masked = |text: &str| har::mask_text(text, &secrets);
        let mut headers: Vec<(String, String)> = request
            .headers
            .iter()
            .filter(|(name, _)| cookie.is_none() || !name.eq_ignore_ascii_case("cookie"))
            .map(|(name, value)| (name.clone(), masked(value)))
            .collect();
        headers.extend(cookie.map(|cookie| ("Cookie".to_owned(), masked(cookie))));
        let (body, body_cut) = shown_body(request, &secrets);
        Self {
            origin: Origin {
                name: masked(&request.origin.name),
                template: masked(&request.origin.template),
                ..request.origin.clone()
            },
            protocol: request.protocol,
            method: request.method.clone(),
            url: masked(&request.url),
            headers,
            body,
            body_cut,
        }
    }

    /// What names the kind of the request: its method, `GQL` or `WS`.
    pub fn label(&self) -> &str {
        self.protocol.label(&self.method)
    }
}

/// The body as it is shown, and whether that is only its start.
fn shown_body(request: &Request, secrets: &[&str]) -> (String, bool) {
    let read = &request.body[..request.body.len().min(MAX_READ)];
    let mut cut = read.len() < request.body.len();
    let mut text = har::mask_text(&String::from_utf8_lossy(read), secrets);
    if cut {
        // A private value the end of `read` goes through was not found: leave out its start.
        let longest = secrets.iter().map(|secret| secret.len()).max().unwrap_or(0);
        text.truncate(text.floor_char_boundary(text.len().saturating_sub(longest)));
    }
    if text.len() > MAX_BYTES {
        text.truncate(text.floor_char_boundary(MAX_BYTES));
        cut = true;
    }
    if !cut {
        let kind = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.as_str());
        text = pretty_body(&text, kind);
    }
    if let Some((end, _)) = text.match_indices('\n').nth(MAX_LINES - 1) {
        text.truncate(end);
        cut = true;
    }
    (text, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(body: &str) -> Request {
        Request {
            method: "POST".into(),
            url: "http://a.test/items?key=sk-secret".into(),
            headers: vec![
                ("Authorization".into(), "Bearer sk-secret".into()),
                ("Cookie".into(), "a=1".into()),
                ("Content-Type".into(), "application/json".into()),
            ],
            body: body.as_bytes().to_vec(),
            masked: vec!["sk-secret".into()],
            ..Request::default()
        }
    }

    #[test]
    fn private_values_are_masked_and_the_cookie_is_the_one_that_was_sent() {
        let request = request("{\"token\":\"sk-secret\",\"seen\":\"captured\"}");
        let sent = Sent::new(&request, Some("a=1; sid=xyz"), &["captured".into()]);
        assert_eq!(sent.url, "http://a.test/items?key=***");
        let header = |name: &str| {
            let mut found = sent.headers.iter().filter(|(other, _)| other == name);
            let value = found.next().map(|(_, value)| value.as_str());
            assert_eq!(found.next(), None, "{name} is there once");
            value
        };
        assert_eq!(header("Authorization"), Some("Bearer ***"));
        assert_eq!(header("Cookie"), Some("a=1; sid=xyz"));
        assert_eq!(
            sent.body,
            "{\n  \"seen\": \"***\",\n  \"token\": \"***\"\n}"
        );
        assert!(!sent.body_cut);
        assert_eq!(Sent::new(&request, None, &[]).headers[1].1, "a=1");
    }

    #[test]
    fn a_long_body_is_cut_and_shows_no_part_of_a_private_value() {
        let sent = Sent::new(&request(&"é".repeat(MAX_BYTES)), None, &[]);
        assert!(sent.body_cut && sent.body.len() <= MAX_BYTES);
        let sent = Sent::new(&request(&"x\n".repeat(MAX_LINES + 5)), None, &[]);
        assert!(sent.body_cut);
        assert_eq!(sent.body.lines().count(), MAX_LINES);
        // The value goes through the end of what is read.
        let long = "s".repeat(MAX_READ);
        let mut request = request(&format!("ab{long}"));
        request.masked = vec![long];
        assert_eq!(Sent::new(&request, None, &[]).body, "");
    }
}
