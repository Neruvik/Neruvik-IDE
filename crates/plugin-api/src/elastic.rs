use rust_i18n::t;

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::Path;

/// Identifier of the REST panel contributed by Elasticsearch.
pub const REST_VIEW: &str = "elastic.rest";
/// Identifier of the diagnostics panel contributed by Elasticsearch.
pub const DIAGNOSTICS_VIEW: &str = "elastic.diagnostics";

/// Required manifest capability for workspace navigation and diagnostics.
pub const WORKSPACE_CAPABILITY: &str = "neruvik.elastic-workspace.v1";

/// Identifier of the navigation contributed by the Elasticsearch plugin.
pub const NAVIGATION_VIEW: &str = "elastic.navigation";

/// The supported renderers in the Elasticsearch workspace.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    #[default]
    Overview,
    Indices,
    Documents,
    Queries,
    Analysis,
    Rest,
    Diagnostics,
    Settings,
}

impl Page {
    /// Returns the stable control ID used to select this page.
    pub fn id(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Indices => "indices",
            Self::Documents => "documents",
            Self::Queries => "queries",
            Self::Analysis => "analysis",
            Self::Rest => "rest",
            Self::Diagnostics => "diagnostics",
            Self::Settings => "settings",
        }
    }
}

/// Identifies the kind of response the diagnostics renderer should expect.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Diagnostic {
    Pending,
    Running,
    Recovery,
    Allocation,
}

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
pub fn parse_query(text: &str) -> Result<(http::Method, String, String), String> {
    let mut lines = text.lines();
    let header = lines
        .by_ref()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .ok_or_else(|| t!("elasticsearch.error.query_example").into_owned())?;
    let mut parts = header.split_whitespace();
    let method = match parts.next().unwrap_or_default() {
        "GET" => http::Method::GET,
        "POST" => http::Method::POST,
        "PUT" => http::Method::PUT,
        "DELETE" => http::Method::DELETE,
        "HEAD" => http::Method::HEAD,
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
}

#[derive(Deserialize, Serialize)]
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
