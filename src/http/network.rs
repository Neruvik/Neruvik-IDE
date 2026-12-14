//! Network settings of the HTTP client: the proxy, the client certificate, and whether the
//! host's certificate is checked.
//!
//! The proxy belongs to the person (Settings › HTTP). The certificate settings belong to an
//! environment and are read from its `SSLConfiguration` object in
//! `http-client.private.env.json`, so a certificate path or a passphrase never reaches a
//! file that is committed.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The key of the environment object that holds the certificate settings.
pub const SSL_KEY: &str = "SSLConfiguration";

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

    fn tunnel_with(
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

/// The certificate settings of one environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ssl {
    /// `false` accepts any certificate of the host.
    pub verify_host: bool,
    pub certificate: Option<PathBuf>,
    pub key: Option<PathBuf>,
    pub passphrase: String,
}

impl Default for Ssl {
    fn default() -> Self {
        Self {
            verify_host: true,
            certificate: None,
            key: None,
            passphrase: String::new(),
        }
    }
}

impl Ssl {
    /// The settings of `environment` in the private environment files from `root` down to
    /// `directory`; a nearer file overrides a value of a farther one. Paths are relative to the
    /// folder of the file that names them.
    pub fn read(directory: &Path, root: &Path, environment: Option<&str>) -> Self {
        let mut found = Self::default();
        let Some(environment) = environment else {
            return found;
        };
        let mut folders = Vec::new();
        let mut current = Some(directory);
        while let Some(folder) = current {
            folders.push(folder.to_path_buf());
            if folder == root || !folder.starts_with(root) {
                break;
            }
            current = folder.parent();
        }
        for folder in folders.into_iter().rev() {
            let Ok(text) = fs::read_to_string(folder.join(super::env::PRIVATE_FILE)) else {
                continue;
            };
            if let Ok(Json::Object(all)) = serde_json::from_str::<Json>(&text) {
                found.merge(&all, environment, &folder);
            }
        }
        found
    }

    fn merge(&mut self, all: &serde_json::Map<String, Json>, environment: &str, folder: &Path) {
        let Some(Json::Object(ssl)) = all
            .get(environment)
            .and_then(|variables| variables.get(SSL_KEY))
        else {
            return;
        };
        if let Some(verify) = ssl.get("verifyHostCertificate").and_then(Json::as_bool) {
            self.verify_host = verify;
        }
        let path = |key: &str| {
            ssl.get(key)
                .and_then(Json::as_str)
                .filter(|path| !path.is_empty())
                .map(|path| folder.join(path))
        };
        if let Some(certificate) = path("clientCertificate") {
            self.certificate = Some(certificate);
        }
        if let Some(key) = path("clientCertificateKey") {
            self.key = Some(key);
        }
        if let Some(passphrase) = ssl
            .get("clientCertificatePassphrase")
            .and_then(Json::as_str)
        {
            passphrase.clone_into(&mut self.passphrase);
        }
    }

    /// The client certificate and its key as one PEM text, when a certificate is configured.
    ///
    /// # Errors
    ///
    /// Fails when a file cannot be read or does not hold a certificate and its key.
    pub fn identity_pem(&self) -> Result<Option<Vec<u8>>, String> {
        let Some(certificate) = &self.certificate else {
            return Ok(None);
        };
        let read = |path: &Path| {
            fs::read(path).map_err(|e| {
                t!(
                    "http.error.certificate_file",
                    path = path.display(),
                    error = e
                )
            })
        };
        let bytes = read(certificate)?;
        Ok(Some(match extension(certificate).as_str() {
            "p12" | "pfx" => pkcs12_to_pem(&bytes, &self.passphrase)?,
            _ => {
                let mut pem = to_pem(&bytes, "CERTIFICATE");
                if let Some(key) = &self.key {
                    pem.push(b'\n');
                    let key = read(key)?;
                    pem.extend(to_pem(&key, key_label(&key)));
                }
                pem
            }
        }))
    }

    /// The identity to present to the host, when a certificate is configured.
    ///
    /// # Errors
    ///
    /// Fails when a file cannot be read or does not hold a certificate and its key.
    pub fn identity(&self) -> Result<Option<reqwest::Identity>, String> {
        let Some(pem) = self.identity_pem()? else {
            return Ok(None);
        };
        reqwest::Identity::from_pem(&pem)
            .map(Some)
            .map_err(|e| t!("http.error.certificate", error = e).into_owned())
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map_or_default(str::to_ascii_lowercase)
}

fn pem_block(label: &str, der: &[u8]) -> Vec<u8> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out.into_bytes()
}

/// The PEM label of a DER private key: PKCS#8 (`SEQUENCE { 0, SEQUENCE … }`), PKCS#1 for
/// RSA (`SEQUENCE { 0, INTEGER … }`) or SEC1 for EC (`SEQUENCE { 1, … }`).
fn key_label(der: &[u8]) -> &'static str {
    let Some(rest) = der.strip_prefix(&[0x30]) else {
        return "PRIVATE KEY";
    };
    // The length of the sequence takes one byte, or a count byte and that many.
    let body = match rest.first() {
        Some(length) if length & 0x80 != 0 => rest.get(1 + usize::from(length & 0x7f)..),
        Some(_) => rest.get(1..),
        None => None,
    };
    match body {
        Some([0x02, 0x01, 0x00, 0x02, ..]) => "RSA PRIVATE KEY",
        Some([0x02, 0x01, 0x01, 0x04, ..]) => "EC PRIVATE KEY",
        _ => "PRIVATE KEY",
    }
}

/// `bytes` as PEM: text that already is PEM stays, DER is wrapped in a `label` block.
fn to_pem(bytes: &[u8], label: &str) -> Vec<u8> {
    if bytes.windows(10).any(|window| window == b"-----BEGIN") {
        bytes.to_vec()
    } else {
        pem_block(label, bytes)
    }
}

/// The private key and the certificate chain of a PKCS#12 file, as one PEM text.
fn pkcs12_to_pem(bytes: &[u8], passphrase: &str) -> Result<Vec<u8>, String> {
    let failed = |error: String| t!("http.error.certificate", error = error).into_owned();
    let store = p12_keystore::KeyStore::from_pkcs12(bytes, passphrase)
        .map_err(|e| failed(e.to_string()))?;
    let (_, chain) = store
        .private_key_chain()
        .ok_or_else(|| failed(t!("http.error.certificate_no_key").into_owned()))?;
    let mut pem = Vec::new();
    for certificate in chain.chain() {
        pem.extend(pem_block("CERTIFICATE", certificate.as_der()));
    }
    pem.extend(pem_block("PRIVATE KEY", chain.key()));
    Ok(pem)
}

/// Everything about the network that one send needs.
#[derive(Clone, Debug, Default)]
pub struct Network {
    pub proxy: Proxy,
    pub ssl: Ssl,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{Request, Transport, send_with, test_certificates::certificates};
    use std::{io, net::TcpListener};

    #[test]
    fn the_private_file_sets_the_certificate_of_an_environment() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join(super::super::env::PRIVATE_FILE),
            r#"{"dev": {"SSLConfiguration": {"verifyHostCertificate": false,
                "clientCertificate": "certs/client.pem", "clientCertificateKey": "certs/client.key",
                "clientCertificatePassphrase": "secret"}}, "prod": {}}"#,
        )?;
        let dev = Ssl::read(dir.path(), dir.path(), Some("dev"));
        assert!(!dev.verify_host);
        assert_eq!(dev.certificate, Some(dir.path().join("certs/client.pem")));
        assert_eq!(dev.key, Some(dir.path().join("certs/client.key")));
        assert_eq!(dev.passphrase, "secret");
        assert_eq!(
            Ssl::read(dir.path(), dir.path(), Some("prod")),
            Ssl::default()
        );
        assert_eq!(Ssl::read(dir.path(), dir.path(), None), Ssl::default());
        Ok(())
    }

    #[test]
    fn der_files_are_wrapped_and_pem_files_are_kept() {
        let wrapped = String::from_utf8(to_pem(&[1, 2, 3], "CERTIFICATE")).unwrap();
        assert_eq!(
            wrapped,
            "-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n"
        );
        let pem = b"-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n";
        assert_eq!(to_pem(pem, "CERTIFICATE"), pem);
    }

    #[test]
    fn a_missing_certificate_file_is_reported() {
        let ssl = Ssl {
            certificate: Some(PathBuf::from("/nope/client.pem")),
            ..Ssl::default()
        };
        let error = ssl.identity().unwrap_err();
        assert!(error.contains("client.pem"), "{error}");
        assert!(Ssl::default().identity().unwrap().is_none());
    }

    #[test]
    fn der_keys_are_labelled_by_their_shape() {
        assert_eq!(
            key_label(&[0x30, 0x0a, 0x02, 0x01, 0x00, 0x30, 0x03]),
            "PRIVATE KEY"
        );
        assert_eq!(
            key_label(&[0x30, 0x0a, 0x02, 0x01, 0x00, 0x02, 0x03]),
            "RSA PRIVATE KEY"
        );
        assert_eq!(
            key_label(&[0x30, 0x82, 0x01, 0x00, 0x02, 0x01, 0x01, 0x04, 0x01]),
            "EC PRIVATE KEY"
        );
        assert_eq!(key_label(&[0x01, 0x02]), "PRIVATE KEY");
    }

    /// A TLS server that demands a client certificate signed by the CA; its port.
    fn tls_server(dir: &Path) -> (std::process::Child, u16) {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let server = std::process::Command::new("openssl")
            .args([
                "s_server",
                "-accept",
                &port.to_string(),
                "-cert",
                "server.pem",
                "-key",
                "server.key",
                "-CAfile",
                "ca.pem",
                "-Verify",
                "1",
                "-www",
                "-quiet",
            ])
            .current_dir(dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the server starts");
        std::thread::sleep(std::time::Duration::from_millis(500));
        (server, port)
    }

    /// Presents each kind of client certificate to a real TLS server that demands one.
    #[test]
    #[ignore = "needs the openssl command"]
    fn every_kind_of_client_certificate_is_presented_to_a_server_that_asks_for_one() {
        let dir = tempfile::tempdir().unwrap();
        certificates(dir.path());
        let (mut server, port) = tls_server(dir.path());
        let send = |ssl: &Ssl| {
            let transport = Transport {
                network: Network {
                    ssl: ssl.clone(),
                    ..Network::default()
                },
                ..Transport::default()
            };
            let request = Request {
                method: "GET".into(),
                url: format!("https://127.0.0.1:{port}/"),
                ..Request::default()
            };
            send_with(&request, &transport)
        };
        let ssl = |certificate: &str, key: Option<&str>| Ssl {
            verify_host: false,
            certificate: Some(dir.path().join(certificate)),
            key: key.map(|key| dir.path().join(key)),
            passphrase: "secret".into(),
        };
        let without = Ssl {
            verify_host: false,
            ..Ssl::default()
        };
        assert!(send(&without).is_err(), "the server demands a certificate");
        let strict = Ssl {
            verify_host: true,
            ..ssl("client.pem", Some("client.key"))
        };
        assert!(
            send(&strict).is_err(),
            "a self-signed host is refused when verifying"
        );
        let cases = [
            (
                "PEM with a PKCS#8 key",
                ssl("client.pem", Some("client.key")),
            ),
            (
                "PEM with an RSA key",
                ssl("client.pem", Some("client-rsa.key")),
            ),
            (
                "DER with a PKCS#8 key",
                ssl("client.der", Some("client-pkcs8.der")),
            ),
            (
                "DER with a PKCS#1 key",
                ssl("client.der", Some("client-pkcs1.der")),
            ),
            ("PKCS#12", ssl("modern.p12", None)),
            ("legacy PKCS#12", ssl("legacy.p12", None)),
        ];
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|(name, ssl)| match send(ssl) {
                Ok(response) if response.status == 200 => None,
                other => Some(format!("{name}: {other:?}")),
            })
            .collect();
        server.kill().unwrap();
        server.wait().unwrap();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_manual_proxy_needs_a_usable_address() {
        let manual = Proxy {
            mode: ProxyMode::Manual,
            host: "proxy.test".into(),
            port: 3128,
            user: "ada".into(),
            password: "pw".into(),
        };
        assert!(manual.build().unwrap().is_some());
        assert!(Proxy::default().build().unwrap().is_none());
        let bad = Proxy {
            host: "bad host".into(),
            ..manual
        };
        assert!(bad.build().is_err());
    }

    #[test]
    fn a_tunnel_goes_through_an_http_proxy_and_says_no_to_the_other_kinds() {
        let target = url::Url::parse("wss://chat.test/socket").unwrap();
        let none = |_: &str| None;
        assert_eq!(Proxy::default().tunnel_with(&target, &none), Ok(None));
        let manual = Proxy {
            mode: ProxyMode::Manual,
            host: "proxy.test".into(),
            port: 3128,
            user: "ada".into(),
            password: "pw".into(),
        };
        let hop = manual.tunnel_with(&target, &none).unwrap().unwrap();
        assert_eq!((hop.host.as_str(), hop.port), ("proxy.test", 3128));
        assert_eq!(hop.auth, Some(("ada".into(), "pw".into())));
        let socks = Proxy {
            host: "socks5://proxy.test:1080".into(),
            ..manual.clone()
        };
        let error = socks.tunnel_with(&target, &none).unwrap_err();
        assert!(error.contains("socks5://proxy.test:1080"), "{error}");
        let direct = Proxy {
            mode: ProxyMode::Direct,
            ..manual
        };
        assert_eq!(direct.tunnel_with(&target, &none), Ok(None));
    }

    #[test]
    fn the_system_proxy_comes_from_the_environment_and_no_proxy_is_honoured() {
        let env = |name: &str| match name {
            "HTTPS_PROXY" => Some("http://u:p@secure.test:8443".to_owned()),
            "HTTP_PROXY" => Some("plain.test:3128".to_owned()),
            "NO_PROXY" => Some("internal.test, .corp.test, 10.0.0.0/8".to_owned()),
            _ => None,
        };
        let system = Proxy::default();
        let tunnel = |url: &str| system.tunnel_with(&url::Url::parse(url).unwrap(), &env);
        let secure = tunnel("wss://chat.test/").unwrap().unwrap();
        assert_eq!((secure.host.as_str(), secure.port), ("secure.test", 8443));
        assert_eq!(secure.auth, Some(("u".into(), "p".into())));
        let plain = tunnel("ws://chat.test/").unwrap().unwrap();
        assert_eq!((plain.host.as_str(), plain.port), ("plain.test", 3128));
        for host in [
            "internal.test",
            "a.corp.test",
            "10.2.3.4",
            "127.0.0.1",
            "localhost",
        ] {
            assert_eq!(tunnel(&format!("ws://{host}/")), Ok(None), "{host}");
        }
        assert!(tunnel("ws://corp.test.example/").unwrap().is_some());
        assert!(tunnel("ws://11.2.3.4/").unwrap().is_some());
    }
}
