//! HTTP digest authentication (RFC 7616): the answer to a `WWW-Authenticate: Digest`
//! challenge, for `Authorization: Digest user password` in a `.http` file.

use super::clock;
use md5::Md5;
use sha2::{Digest as _, Sha256};

/// What a `WWW-Authenticate: Digest …` header asks for.
#[derive(Debug, PartialEq, Eq)]
pub struct Challenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    sha256: bool,
    /// Whether the server accepts `qop=auth`.
    qop_auth: bool,
}

/// The `key=value` and `key="value"` pairs after the scheme.
fn parameters(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((key, after)) = rest.split_once('=') {
        let key = key
            .trim()
            .trim_start_matches(',')
            .trim()
            .to_ascii_lowercase();
        let after = after.trim_start();
        let (value, tail) = if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            (
                quoted[..end].to_owned(),
                quoted.get(end + 1..).unwrap_or(""),
            )
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (after[..end].trim().to_owned(), &after[end..])
        };
        found.push((key, value));
        rest = tail;
    }
    found
}

impl Challenge {
    /// The challenge in a `WWW-Authenticate` header value; none when it is another scheme.
    pub fn parse(header: &str) -> Option<Self> {
        let (scheme, rest) = header.trim().split_once(char::is_whitespace)?;
        if !scheme.eq_ignore_ascii_case("digest") {
            return None;
        }
        let pairs = parameters(rest);
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        let algorithm = get("algorithm").unwrap_or_default().to_ascii_lowercase();
        if !matches!(algorithm.as_str(), "" | "md5" | "sha-256") {
            return None;
        }
        Some(Self {
            realm: get("realm").unwrap_or_default(),
            nonce: get("nonce")?,
            opaque: get("opaque"),
            sha256: algorithm == "sha-256",
            qop_auth: get("qop").is_none_or(|qop| {
                qop.split(',')
                    .any(|option| option.trim().eq_ignore_ascii_case("auth"))
            }),
        })
    }

    fn hash(&self, text: &str) -> String {
        let bytes = if self.sha256 {
            Sha256::digest(text.as_bytes()).to_vec()
        } else {
            Md5::digest(text.as_bytes()).to_vec()
        };
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The `Authorization` header value that answers the challenge for `method` and `uri`
    /// (the path and query of the request).
    pub fn answer(&self, user: &str, password: &str, method: &str, uri: &str) -> String {
        self.answer_with(user, password, method, uri, &clock::uuid().replace('-', ""))
    }

    fn answer_with(
        &self,
        user: &str,
        password: &str,
        method: &str,
        uri: &str,
        cnonce: &str,
    ) -> String {
        let ha1 = self.hash(&format!("{user}:{}:{password}", self.realm));
        let ha2 = self.hash(&format!("{method}:{uri}"));
        let nonce = &self.nonce;
        let mut header = format!(
            "Digest username=\"{user}\", realm=\"{}\", nonce=\"{nonce}\", uri=\"{uri}\"",
            self.realm
        );
        let response = if self.qop_auth {
            let response = self.hash(&format!("{ha1}:{nonce}:00000001:{cnonce}:auth:{ha2}"));
            header.push_str(&format!(", qop=auth, nc=00000001, cnonce=\"{cnonce}\""));
            response
        } else {
            self.hash(&format!("{ha1}:{nonce}:{ha2}"))
        };
        header.push_str(&format!(", response=\"{response}\""));
        if self.sha256 {
            header.push_str(", algorithm=SHA-256");
        }
        if let Some(opaque) = &self.opaque {
            header.push_str(&format!(", opaque=\"{opaque}\""));
        }
        header
    }
}

/// `user password` of an `Authorization: Digest user password` header value.
pub fn credentials(value: &str) -> Option<(String, String)> {
    let rest = value.trim();
    let (scheme, rest) = rest.split_once(char::is_whitespace)?;
    if !scheme.eq_ignore_ascii_case("digest") {
        return None;
    }
    let (user, password) = rest.trim().split_once(char::is_whitespace)?;
    Some((user.trim().to_owned(), password.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_of_rfc_2617_is_answered_correctly() {
        // https://www.rfc-editor.org/rfc/rfc2617#section-3.5, with qop=auth.
        let challenge = Challenge::parse(
            "Digest realm=\"testrealm@host.com\", qop=\"auth,auth-int\", \
             nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"",
        )
        .unwrap();
        let header = challenge.answer_with(
            "Mufasa",
            "Circle Of Life",
            "GET",
            "/dir/index.html",
            "0a4f113b",
        );
        assert!(
            header.contains("response=\"6629fae49393a05397450978507c4ef1\""),
            "{header}"
        );
        assert!(header.contains("opaque=\"5ccc069c403ebaf9f0171e9517f40e41\""));
        assert!(header.starts_with("Digest username=\"Mufasa\""));
    }

    #[test]
    fn only_digest_challenges_with_known_algorithms_are_taken() {
        assert!(Challenge::parse("Basic realm=\"x\"").is_none());
        assert!(Challenge::parse("Digest realm=\"x\", nonce=\"n\", algorithm=SHA-512").is_none());
        assert!(Challenge::parse("Digest realm=\"x\", nonce=\"n\", algorithm=SHA-256").is_some());
        assert!(Challenge::parse("Digest realm=\"x\"").is_none());
    }

    #[test]
    fn credentials_are_the_two_words_after_the_scheme() {
        assert_eq!(
            credentials("Digest ada secret"),
            Some(("ada".into(), "secret".into()))
        );
        assert_eq!(credentials("Digest onlyone"), None);
        assert_eq!(credentials("Basic a b"), None);
    }
}
