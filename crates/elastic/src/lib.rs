// Use the shared catalog with rust-i18n's default (unminified) keys.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
#[macro_use]
extern crate rust_i18n;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::io::Read;
use std::{path::Path, time::Duration};

pub mod worker;

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub url: String,
    pub username: String,
    pub auth: Auth,
    /// Loaded from local trust decisions, never from a checkout.
    #[serde(skip)]
    pub ca_file: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    Basic,
    ApiKey,
}

/// # Errors
/// Rejects invalid base URLs and paths that could escape the configured endpoint.
pub fn endpoint(base: &str, path: &str) -> Result<url::Url, String> {
    let mut url = url::Url::parse(base.trim())
        .map_err(|_| t!("elasticsearch.error.invalid_url").into_owned())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(t!("elasticsearch.error.url_shape").into_owned());
    }
    if !path.starts_with('/') || path.starts_with("//") || path.contains('#') || path.contains('\\')
    {
        return Err(t!("elasticsearch.error.path_slash").into_owned());
    }
    let prefix = url.path().trim_end_matches('/').to_owned();
    let (path, query) = path
        .split_once('?')
        .map_or((path, None), |(p, q)| (p, Some(q)));
    if path
        .split('/')
        .any(|part| matches!(part, "." | "..") || part.to_ascii_lowercase().contains("%2e"))
    {
        return Err(t!("elasticsearch.error.path_segment").into_owned());
    }
    url.set_path(&format!("{prefix}{path}"));
    url.set_query(query);
    Ok(url)
}

/// # Errors
/// Rejects unsupported methods and malformed or multiple queries.
pub fn parse_query(text: &str) -> Result<(reqwest::Method, String, String), String> {
    let mut lines = text.lines();
    let header = lines
        .by_ref()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .ok_or_else(|| t!("elasticsearch.error.query_example").into_owned())?;
    let mut parts = header.split_whitespace();
    let method = match parts.next().unwrap_or_default() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "DELETE" => reqwest::Method::DELETE,
        "HEAD" => reqwest::Method::HEAD,
        _ => return Err(t!("elasticsearch.error.methods").into_owned()),
    };
    let path = parts
        .next()
        .ok_or_else(|| t!("elasticsearch.error.no_path").into_owned())?;
    if parts.next().is_some() {
        return Err(t!("elasticsearch.error.first_line").into_owned());
    }
    let body = lines.collect::<Vec<_>>().join("\n");
    if body
        .lines()
        .any(|line| line.trim_start().starts_with("###"))
    {
        return Err(t!("elasticsearch.error.one_query").into_owned());
    }
    Ok((method, path.to_owned(), body))
}
/// Fails when credentials would travel over plain HTTP to a non-loopback host.
/// # Errors
/// Rejects plaintext HTTP outside the loopback interface.
pub fn check_transport(url: &url::Url) -> Result<(), String> {
    let loopback = match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if url.scheme() == "http" && !loopback {
        return Err(t!("elasticsearch.error.plain_http").into_owned());
    }
    Ok(())
}

impl Config {
    /// # Errors
    /// Rejects relative paths and certificates configured for plaintext HTTP.
    pub fn ca_path(&self, url: &url::Url) -> Result<Option<&str>, String> {
        let path = self.ca_file.trim();
        if path.is_empty() {
            return Ok(None);
        }
        if url.scheme() != "https" || !Path::new(path).is_absolute() {
            return Err(t!("es.connection.ca_path").into_owned());
        }
        Ok(Some(path))
    }

    /// # Errors
    /// Fails when the trusted certificates cannot be loaded or the client cannot be built.
    pub fn client(&self, url: &url::Url) -> Result<reqwest::blocking::Client, String> {
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(path) = self.ca_path(url)? {
            let pem = std::fs::read(path).map_err(|error| {
                t!("es.connection.ca_read", path = path, error = error).into_owned()
            })?;
            let certificates = reqwest::Certificate::from_pem_bundle(&pem).map_err(|error| {
                t!("es.connection.ca_invalid", path = path, error = error).into_owned()
            })?;
            if certificates.is_empty() {
                return Err(t!("es.connection.ca_empty", path = path).into_owned());
            }
            for certificate in certificates {
                builder = builder.add_root_certificate(certificate);
            }
        }
        builder
            .build()
            .map_err(|error| t!("elasticsearch.error.client", error = error).into_owned())
    }
}

/// # Errors
/// Propagates validation, transport and response errors.
pub fn request(
    config: &Config,
    secret: Option<&str>,
    method: reqwest::Method,
    path: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let response = request_with_headers(config, secret, method, path, body)?;
    Ok((response.code, response.body))
}

#[derive(Serialize, Deserialize)]
pub struct HttpResponse {
    pub code: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

impl HttpResponse {
    pub fn success(&self) -> bool {
        (200..300).contains(&self.code)
    }
}

/// # Errors
/// A failed worker request is never replayed, even for an unavailable worker.
pub fn request_with_headers(
    config: &Config,
    secret: Option<&str>,
    method: reqwest::Method,
    path: &str,
    body: &str,
) -> Result<HttpResponse, String> {
    #[cfg(debug_assertions)]
    if std::env::var_os("NERUVIK_ELASTIC_WORKER").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let request = worker::Request::new(config, secret, &method, path, body);
        let reply = std::env::current_exe()
            .and_then(|exe| {
                let binary =
                    exe.with_file_name(format!("neruvik-elastic{}", std::env::consts::EXE_SUFFIX));
                request.send(&binary)
            })
            .map_err(|error| t!("elasticsearch.error.worker", error = error).into_owned())?;
        let worker::Reply::V1(result) = reply;
        return result;
    }
    execute(config, secret, method, path, body)
}

/// # Errors
/// Returns the validation, transport or response error for this single request.
pub fn execute(
    config: &Config,
    secret: Option<&str>,
    method: reqwest::Method,
    path: &str,
    body: &str,
) -> Result<HttpResponse, String> {
    let url = endpoint(&config.url, path)?;
    if config.auth != Auth::None {
        check_transport(&url)?;
    }
    let client = config.client(&url)?;
    let payload = request_body(url.path(), body);
    let mut request = client
        .request(method, url)
        .header(reqwest::header::ACCEPT, "application/json");
    match config.auth {
        Auth::None => {}
        Auth::Basic => request = request.basic_auth(&config.username, secret),
        Auth::ApiKey => {
            request = request.header(
                reqwest::header::AUTHORIZATION,
                format!("ApiKey {}", secret.unwrap_or_default()),
            );
        }
    }
    if let Some((content_type, body)) = payload {
        request = request
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body.into_owned());
    }
    let response = request
        .send()
        .map_err(|e| t!("elasticsearch.error.connection", error = e.without_url()).into_owned())?;
    let code = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| !name.as_str().eq_ignore_ascii_case("set-cookie"))
        .map(|(name, value)| {
            let value = if value.is_sensitive() {
                "<redacted>"
            } else {
                value.to_str().unwrap_or("<binary>")
            };
            (name.to_string(), value.to_owned())
        })
        .collect();
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| t!("elasticsearch.error.read", error = e).into_owned())?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(t!("elasticsearch.error.too_large").into_owned());
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let formatted = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or(text);
    Ok(HttpResponse {
        code,
        body: formatted,
        headers,
    })
}

pub fn request_body<'a>(path: &str, body: &'a str) -> Option<(&'static str, Cow<'a, str>)> {
    if body.trim().is_empty() {
        return None;
    }
    let ndjson = ["/_bulk", "/_msearch", "/_msearch/template"]
        .iter()
        .any(|suffix| path.trim_end_matches('/').ends_with(suffix));
    if !ndjson {
        return Some(("application/json", Cow::Borrowed(body)));
    }
    let body = if body.ends_with('\n') {
        Cow::Borrowed(body)
    } else {
        Cow::Owned(format!("{body}\n"))
    };
    Some(("application/x-ndjson", body))
}
