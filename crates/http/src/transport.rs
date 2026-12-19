//! HTTP requests carried over the native plugin protocol.
use crate::cookies::Cookie;
use neruvik_plugin_api::Identity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

pub const PLUGIN: &str = "neruvik-http-client";
pub const PLUGIN_ID: &str = "neruvik.http";
pub const OPEN: &str = "http/open";
pub const READ: &str = "http/read";
pub const CLOSE: &str = "http/close";
pub const CAPABILITY: &str = "neruvik.http.v1";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

pub fn identity() -> Identity {
    Identity {
        id: PLUGIN_ID.into(),
        protocol_version: neruvik_plugin_api::VERSION,
        capabilities: vec![CAPABILITY.into()],
    }
}

/// How the client reaches the network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// The proxy of the system: the `HTTP_PROXY` and `HTTPS_PROXY` variables, and on macOS the
    /// network settings.
    #[default]
    System,
    /// Straight to the host, whatever the system says.
    Direct,
    /// The host and port written in the settings.
    Manual,
}

/// The proxy to use for a request.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proxy {
    pub mode: ProxyMode,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Read from the credential store when the request is sent.
    pub password: String,
}

impl Proxy {
    /// The proxy as reqwest wants it, or why the settings cannot be used.
    ///
    /// # Errors
    ///
    /// Fails when the manual host and port do not make a URL.
    pub fn build(&self) -> Result<Option<reqwest::Proxy>, String> {
        if self.mode != ProxyMode::Manual {
            return Ok(None);
        }
        let host = self.host.trim();
        let address = if host.contains("://") {
            host.to_owned()
        } else {
            format!("http://{host}:{}", self.port)
        };
        let mut proxy = reqwest::Proxy::all(&address)
            .map_err(|e| t!("http.error.proxy", address = address, error = e).into_owned())?;
        if !self.user.is_empty() {
            proxy = proxy.basic_auth(&self.user, &self.password);
        }
        Ok(Some(proxy))
    }
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Proxy")
            .field("mode", &self.mode)
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// A proxy that a tunnel is opened through, as an address and the credentials for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hop {
    pub host: String,
    pub port: u16,
    pub auth: Option<(String, String)>,
}

/// The environment variables that name the proxy for a target, the first one set wins.
fn proxy_variables(tls: bool) -> [&'static str; 4] {
    if tls {
        ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
    } else {
        ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    }
}

/// Whether `host` is an address of this computer, which no proxy is asked about.
fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Whether `address` lies in the network `net` (`10.0.0.0/8`).
fn in_network(address: std::net::IpAddr, net: &str) -> bool {
    let Some((base, bits)) = net.split_once('/') else {
        return false;
    };
    let (Ok(base), Ok(bits)) = (base.parse::<std::net::IpAddr>(), bits.parse::<u32>()) else {
        return false;
    };
    let widen = |address: std::net::IpAddr| match address {
        std::net::IpAddr::V4(v4) => (u128::from(u32::from(v4)), 32),
        std::net::IpAddr::V6(v6) => (u128::from(v6), 128),
    };
    let ((a, a_bits), (b, b_bits)) = (widen(address), widen(base));
    if a_bits != b_bits || bits > a_bits {
        return false;
    }
    let shift = a_bits - bits;
    shift == 128 || a >> shift == b >> shift
}

/// Whether `no_proxy` (the list in `NO_PROXY`) names `host`: loopback addresses always do.
fn bypassed(host: &str, no_proxy: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if is_loopback(&host) {
        return true;
    }
    let address = host.parse::<std::net::IpAddr>().ok();
    no_proxy
        .split(',')
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            let domain = entry.trim_start_matches("*.").trim_start_matches('.');
            entry == "*"
                || host == domain
                || host.ends_with(&format!(".{domain}"))
                || address.is_some_and(|address| in_network(address, &entry))
        })
}

/// The proxy named by `address` (`http://user:pw@host:3128`, or only `host:3128`).
fn hop_of(address: &str, credentials: Option<(&str, &str)>) -> Result<Hop, String> {
    let text = if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    let url = url::Url::parse(&text)
        .map_err(|e| t!("http.error.proxy", address = address, error = e).into_owned())?;
    if url.scheme() != "http" {
        return Err(t!("http.ws.proxy_unsupported", address = address).into_owned());
    }
    let host = url
        .host_str()
        .ok_or_else(|| t!("http.error.proxy", address = address, error = "no host").into_owned())?;
    let auth = credentials
        .map(|(user, password)| (user.to_owned(), password.to_owned()))
        .or_else(|| {
            (!url.username().is_empty()).then(|| {
                (
                    url.username().to_owned(),
                    url.password().unwrap_or_default().to_owned(),
                )
            })
        });
    Ok(Hop {
        host: host.trim_matches(['[', ']']).to_owned(),
        port: url.port_or_known_default().unwrap_or(80),
        auth,
    })
}

impl Proxy {
    /// The proxy a WebSocket connection to `target` goes through, or none for a direct one.
    ///
    /// A tunnel is opened through an `http://` proxy only. A proxy of another kind (SOCKS, or
    /// one reached over TLS) is an error and is never skipped quietly. The proxy of the system
    /// is read from the `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` variables; the
    /// network settings of the operating system are not read.
    ///
    /// # Errors
    ///
    /// Fails when the proxy is of a kind that cannot be used, or its address is not one.
    pub fn tunnel(&self, target: &url::Url) -> Result<Option<Hop>, String> {
        self.tunnel_with(target, &|name| std::env::var(name).ok())
    }

    /// Resolves the proxy using the supplied environment lookup.
    ///
    /// # Errors
    /// Returns an error when the selected proxy cannot open a tunnel.
    pub fn tunnel_with(
        &self,
        target: &url::Url,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Option<Hop>, String> {
        let host = target.host_str().unwrap_or_default();
        match self.mode {
            ProxyMode::Direct => Ok(None),
            ProxyMode::Manual => {
                let host = self.host.trim();
                if host.is_empty() {
                    return Ok(None);
                }
                let address = if host.contains("://") {
                    host.to_owned()
                } else {
                    format!("{host}:{}", self.port)
                };
                let credentials =
                    (!self.user.is_empty()).then_some((self.user.as_str(), self.password.as_str()));
                hop_of(&address, credentials).map(Some)
            }
            ProxyMode::System => {
                let tls = matches!(target.scheme(), "wss" | "https");
                let named = proxy_variables(tls)
                    .into_iter()
                    .find_map(|name| env(name).filter(|value| !value.trim().is_empty()));
                let Some(address) = named else {
                    return Ok(None);
                };
                let no_proxy = env("NO_PROXY")
                    .or_else(|| env("no_proxy"))
                    .unwrap_or_default();
                if bypassed(host, &no_proxy) {
                    return Ok(None);
                }
                hop_of(address.trim(), None).map(Some)
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Upload {
    Inline(Vec<u8>),
    File(PathBuf),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub id: u64,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Upload>,
    pub no_redirect: bool,
    pub timeout: Duration,
    pub connection_timeout: Duration,
    pub proxy: Proxy,
    pub verify_host: bool,
    pub identity_pem: Option<Vec<u8>>,
    pub jar: Option<Vec<Cookie>>,
    pub save_cookies: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CookieUpdate {
    pub url: url::Url,
    pub headers: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Head {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub elapsed_ms: u128,
    pub cookies: Vec<CookieUpdate>,
}

pub const WS_OPEN: &str = "http/websocket/open";
pub const WS_READ: &str = "http/websocket/read";
pub const WS_SEND: &str = "http/websocket/send";
pub const WS_CLOSE: &str = "http/websocket/close";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WsOpen {
    pub id: u64,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub cookie: Option<String>,
    pub timeout: Duration,
    pub connection_timeout: Duration,
    pub proxy: Proxy,
    pub verify_host: bool,
    pub identity_pem: Option<Vec<u8>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WsHead {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub elapsed_ms: u128,
    pub notes: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WsSend {
    pub id: u64,
    pub text: String,
}

/// Encoded frame payloads stay within the protocol limit even for binary messages.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WsRead {
    Frame { opcode: u8, data: String },
    Close { code: Option<u16>, reason: String },
    Idle,
    End,
    Failed { message: String },
}
