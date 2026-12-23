//! The cookie jar of a project: cookies received from responses, kept in
//! `.neruvik/http/cookies.json` and sent back to the hosts they belong to.

use super::clock;
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// The file of the jar, below the project's data folder.
pub const FILE: &str = "http/cookies.json";

/// How many cookies the jar keeps; the oldest ones go first.
pub const CAPACITY: usize = 500;

/// One stored cookie.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// The host, or for a cookie that is not host-only, the domain it was set for.
    pub domain: String,
    #[serde(default)]
    pub host_only: bool,
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    /// Seconds since 1970 after which the cookie is gone; none for a session cookie.
    #[serde(default)]
    pub expires: Option<u64>,
    /// Seconds since 1970 when it was stored, which decides what goes when the jar is full.
    pub created: u64,
}

impl Cookie {
    fn matches(&self, host: &str, path: &str, https: bool, now: u64) -> bool {
        let domain_ok = if self.host_only {
            host == self.domain
        } else {
            host == self.domain
                || host
                    .strip_suffix(self.domain.as_str())
                    .is_some_and(|front| front.ends_with('.'))
        };
        let path_ok = path == self.path
            || path
                .strip_prefix(self.path.as_str())
                .is_some_and(|rest| self.path.ends_with('/') || rest.starts_with('/'));
        domain_ok
            && path_ok
            && (https || !self.secure)
            && self.expires.is_none_or(|expires| expires > now)
    }
}

/// The part of a `Set-Cookie` header that names the cookie, and what it says about itself.
fn parse(header: &str, host: &str, request_path: &str, now: u64) -> Option<ParsedCookie> {
    let mut parts = header.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut cookie = Cookie {
        name: name.to_owned(),
        value: value.trim().to_owned(),
        domain: host.to_owned(),
        host_only: true,
        path: default_path(request_path),
        secure: false,
        expires: None,
        created: now,
    };
    let mut max_age: Option<i64> = None;
    for attribute in parts {
        let (key, text) = attribute
            .split_once('=')
            .map_or((attribute.trim(), ""), |(key, text)| {
                (key.trim(), text.trim())
            });
        match key.to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = text.trim_start_matches('.').to_ascii_lowercase();
                let same = host == domain || host.ends_with(&format!(".{domain}"));
                if domain.is_empty() || !same {
                    // A cookie for a domain the response does not belong to is refused.
                    return None;
                }
                cookie.domain = domain;
                cookie.host_only = false;
            }
            "path" if text.starts_with('/') => text.clone_into(&mut cookie.path),
            "secure" => cookie.secure = true,
            "expires" => cookie.expires = clock::parse_http_date(text),
            "max-age" => max_age = text.parse().ok(),
            _ => {}
        }
    }
    if let Some(seconds) = max_age {
        cookie.expires =
            Some(u64::try_from(seconds).map_or(0, |seconds| now.saturating_add(seconds)));
    }
    let expired = cookie.expires.is_some_and(|expires| expires <= now);
    Some(ParsedCookie { cookie, expired })
}

struct ParsedCookie {
    cookie: Cookie,
    expired: bool,
}

/// The directory of a request path, which is where a cookie without `Path` applies.
fn default_path(request_path: &str) -> String {
    match request_path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(at) => request_path[..at].to_owned(),
    }
}

#[derive(Default)]
struct State {
    cookies: Vec<Cookie>,
    changed: bool,
}

/// The cookies of a project. Cheap to share: the sender and the cookie store of the HTTP
/// client use the same one.
#[derive(Default)]
pub struct Jar {
    state: Mutex<State>,
}

#[derive(Serialize, Deserialize, Default)]
struct Stored {
    cookies: Vec<Cookie>,
}

impl Jar {
    /// The jar saved in `path`; an empty one when the file is missing or unreadable.
    pub fn load(path: &Path) -> Self {
        let cookies = fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Stored>(&text).ok())
            .map_or_default(|stored| stored.cookies);
        Self {
            state: Mutex::new(State {
                cookies,
                changed: false,
            }),
        }
    }

    pub fn snapshot(&self) -> Vec<Cookie> {
        self.state().cookies.clone()
    }

    pub fn from_snapshot(cookies: Vec<Cookie>) -> Self {
        Self {
            state: Mutex::new(State {
                cookies,
                changed: false,
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn len(&self) -> usize {
        self.state().cookies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Stores the `Set-Cookie` values `headers` of a response from `url`. A cookie with the
    /// same name, domain and path replaces the old one; one that has expired removes it.
    pub fn store<'a>(&self, headers: impl IntoIterator<Item = &'a str>, url: &url::Url) {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        let now = clock::unix_seconds(SystemTime::now());
        let mut state = self.state();
        for header in headers {
            let Some(ParsedCookie { cookie, expired }) = parse(header, &host, url.path(), now)
            else {
                continue;
            };
            state.cookies.retain(|old| {
                !(old.name == cookie.name && old.domain == cookie.domain && old.path == cookie.path)
            });
            if !expired {
                state.cookies.push(cookie);
            }
            state.changed = true;
        }
        let excess = state.cookies.len().saturating_sub(CAPACITY);
        if excess > 0 {
            state.cookies.sort_by_key(|cookie| cookie.created);
            state.cookies.drain(..excess);
        }
    }

    /// The `Cookie` header value for a request to `url`: the cookies that match, the most
    /// specific path first.
    pub fn header(&self, url: &url::Url) -> Option<String> {
        let host = url.host_str()?.to_ascii_lowercase();
        let https = url.scheme() == "https";
        let now = clock::unix_seconds(SystemTime::now());
        let mut found: Vec<Cookie> = self
            .state()
            .cookies
            .iter()
            .filter(|cookie| cookie.matches(&host, url.path(), https, now))
            .cloned()
            .collect();
        if found.is_empty() {
            return None;
        }
        found.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then(a.created.cmp(&b.created))
        });
        Some(
            found
                .iter()
                .map(|cookie| format!("{}={}", cookie.name, cookie.value))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    /// Removes every cookie.
    pub fn clear(&self) {
        let mut state = self.state();
        state.changed = !state.cookies.is_empty();
        state.cookies.clear();
    }

    /// Writes the jar to `path` when it changed since it was loaded or last written.
    ///
    /// # Errors
    ///
    /// Fails when the folder or the file cannot be written.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut state = self.state();
        if !state.changed {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&Stored {
            cookies: state.cookies.clone(),
        })?;
        write_private(path, &text)?;
        state.changed = false;
        Ok(())
    }
}

/// Writes `text` so that only the owner can read it: the jar holds session cookies.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, text)
    }
}

impl reqwest::cookie::CookieStore for Jar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
        let texts: Vec<&str> = headers.filter_map(|value| value.to_str().ok()).collect();
        self.store(texts, url);
    }

    fn cookies(&self, url: &url::Url) -> Option<HeaderValue> {
        self.header(url)
            .and_then(|text| HeaderValue::from_str(&text).ok())
    }
}

/// The place of the jar of the project at `root`.
pub fn path(root: &Path) -> PathBuf {
    root.join(".neruvik").join(FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> url::Url {
        url::Url::parse(text).expect("a URL")
    }

    #[test]
    fn a_cookie_is_sent_back_to_its_host_and_path_only() {
        let jar = Jar::default();
        jar.store(
            ["sid=abc; Path=/api; HttpOnly", "theme=dark"],
            &url("http://a.test/login"),
        );
        assert_eq!(
            jar.header(&url("http://a.test/api/users")).as_deref(),
            Some("sid=abc; theme=dark")
        );
        assert_eq!(
            jar.header(&url("http://a.test/other")).as_deref(),
            Some("theme=dark")
        );
        assert_eq!(jar.header(&url("http://b.test/api")), None);
        assert_eq!(jar.header(&url("http://sub.a.test/")), None);
    }

    #[test]
    fn domain_cookies_reach_subdomains_and_secure_ones_need_https() {
        let jar = Jar::default();
        jar.store(
            ["wide=1; Domain=.a.test", "safe=2; Secure"],
            &url("https://www.a.test/"),
        );
        assert_eq!(
            jar.header(&url("http://api.a.test/")).as_deref(),
            Some("wide=1")
        );
        assert_eq!(
            jar.header(&url("https://www.a.test/")).as_deref(),
            Some("wide=1; safe=2")
        );
        // A response cannot set a cookie for a domain that is not its own.
        jar.store(["evil=1; Domain=other.test"], &url("https://www.a.test/"));
        assert_eq!(jar.len(), 2);
    }

    #[test]
    fn a_new_value_replaces_the_old_and_an_expired_cookie_removes_it() {
        let jar = Jar::default();
        let at = url("http://a.test/");
        jar.store(["sid=1"], &at);
        jar.store(["sid=2"], &at);
        assert_eq!(jar.header(&at).as_deref(), Some("sid=2"));
        jar.store(["sid=; Max-Age=0"], &at);
        assert!(jar.is_empty());
        jar.store(["old=1; Expires=Thu, 01 Jan 1970 00:00:10 GMT"], &at);
        assert!(jar.is_empty());
    }

    #[test]
    fn the_jar_keeps_a_limited_number_of_cookies() {
        let jar = Jar::default();
        let at = url("http://a.test/");
        for n in 0..CAPACITY + 20 {
            jar.store([format!("c{n}=1").as_str()], &at);
        }
        assert_eq!(jar.len(), CAPACITY);
    }

    #[test]
    fn the_jar_survives_a_restart_and_can_be_cleared() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("http/cookies.json");
        let jar = Jar::load(&file);
        jar.store(["sid=abc"], &url("http://a.test/"));
        jar.save(&file)?;
        let again = Jar::load(&file);
        assert_eq!(
            again.header(&url("http://a.test/x")).as_deref(),
            Some("sid=abc")
        );
        again.clear();
        again.save(&file)?;
        assert!(Jar::load(&file).is_empty());
        Ok(())
    }
}
