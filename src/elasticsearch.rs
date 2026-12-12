use super::{App, Context, Dock, Duration, Path, Receiver, TryRecvError, Value, credentials, mpsc};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::Read;

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub url: String,
    pub username: String,
    pub auth: Auth,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    Basic,
    ApiKey,
}

#[derive(Default)]
pub struct Panel {
    environment: String,
    pub(super) result: String,
    job: Option<Receiver<Result<String, String>>>,
}

pub(super) fn endpoint(base: &str, path: &str) -> Result<url::Url, String> {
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

pub(super) fn parse_query(text: &str) -> Result<(reqwest::Method, String, String), String> {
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

const SERVICE: &str = "Neruvik Elasticsearch";
/// The service name of credentials saved before the rename.
const LEGACY_SERVICE: &str = "Kern Elasticsearch";

fn account(root: &Path, environment: &str) -> String {
    format!("{}::{environment}", root.display())
}

pub(super) fn entry(root: &Path, environment: &str) -> Result<keyring::Entry, String> {
    credentials::entry(SERVICE, &account(root, environment))
}

/// A secret together with the origin it was saved for.
#[derive(Deserialize, Serialize)]
struct BoundSecret {
    origin: String,
    secret: String,
}

/// The scheme, host and port of a cluster address.
pub(super) fn origin(base: &str) -> Result<String, String> {
    Ok(endpoint(base, "/")?.origin().ascii_serialization())
}

/// Saves `secret` in the credential store, bound to the origin of `url`.
pub(super) fn save_secret(
    root: &Path,
    environment: &str,
    url: &str,
    secret: &str,
) -> Result<(), String> {
    let bound = BoundSecret {
        origin: origin(url)?,
        secret: secret.to_owned(),
    };
    let value = serde_json::to_string(&bound).map_err(|e| e.to_string())?;
    entry(root, environment)?
        .set_password(&value)
        .map_err(|e| e.to_string())
}

/// The secret from a stored value, when it was saved for the origin of `url`.
fn unbind_secret(stored: &str, url: &str) -> Result<String, String> {
    let Ok(bound) = serde_json::from_str::<BoundSecret>(stored) else {
        return Err(t!("elasticsearch.error.unbound").into_owned());
    };
    if bound.origin != origin(url)? {
        return Err(t!("elasticsearch.error.origin_changed", origin = bound.origin).into_owned());
    }
    Ok(bound.secret)
}

/// Fails when credentials would travel over plain HTTP to a non-loopback host.
pub(super) fn check_transport(url: &url::Url) -> Result<(), String> {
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

pub(super) fn request(
    config: &Config,
    secret: Option<&str>,
    method: reqwest::Method,
    path: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let response = request_with_headers(config, secret, method, path, body)?;
    Ok((response.code, response.body))
}

pub(super) struct HttpResponse {
    pub(super) code: u16,
    pub(super) body: String,
    pub(super) headers: Vec<(String, String)>,
}

impl HttpResponse {
    pub(super) fn success(&self) -> bool {
        (200..300).contains(&self.code)
    }
}

pub(super) fn request_with_headers(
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
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| t!("elasticsearch.error.client", error = e).into_owned())?;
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

fn request_body<'a>(path: &str, body: &'a str) -> Option<(&'static str, Cow<'a, str>)> {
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

pub(super) fn curl(
    config: &Config,
    method: &reqwest::Method,
    path: &str,
    body: &str,
) -> Result<String, String> {
    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\"'\"'"))
    }

    let url = endpoint(&config.url, path)?;
    let method_flag = if *method == reqwest::Method::HEAD {
        "--head".into()
    } else {
        format!("-X {method}")
    };
    let mut command = format!(
        "curl {method_flag} {} -H 'Accept: application/json'",
        quote(url.as_str())
    );
    match config.auth {
        Auth::None => {}
        Auth::Basic => command.push_str(&format!(" -u {}", quote(&config.username))),
        Auth::ApiKey => {
            command.push_str(" -H \"Authorization: ApiKey ${ES_API_KEY:?\"set ES_API_KEY\"}\"");
        }
    }
    if let Some((content_type, body)) = request_body(url.path(), body) {
        command.push_str(&format!(
            " -H 'Content-Type: {content_type}' --data-binary "
        ));
        command.push_str(&quote(&body));
    }
    Ok(command)
}

pub(super) fn read_secret(
    config: &Config,
    root: &Path,
    environment: &str,
) -> Result<Option<String>, String> {
    if config.auth == Auth::None {
        return Ok(None);
    }
    let stored = credentials::password(SERVICE, LEGACY_SERVICE, &account(root, environment))
        .map_err(|_| t!("elasticsearch.error.no_credentials").into_owned())?;
    unbind_secret(&stored, &config.url).map(Some)
}

fn fetch(config: &Config, root: &Path, environment: &str, query: &str) -> Result<String, String> {
    let (method, path, body) = parse_query(query)?;
    let secret = read_secret(config, root, environment)?;
    let (status, response) = request(config, secret.as_deref(), method, &path, &body)?;
    Ok(format!("HTTP {status}\n\n{response}"))
}

impl App {
    fn sync_elastic_environment(&mut self) {
        if self.elastic.environment != self.environment {
            self.elastic = Panel {
                environment: self.environment.clone(),
                ..Panel::default()
            };
        }
    }

    fn start_elastic(&mut self, ctx: &Context, query: String) {
        self.sync_elastic_environment();
        if self.elastic.job.is_some() {
            return;
        }
        let Some(workspace) = &self.workspace else {
            return;
        };
        let Some(config) = workspace
            .settings
            .elasticsearch
            .get(&self.environment)
            .cloned()
        else {
            self.configure_elastic_environment(ctx);
            return;
        };
        let root = workspace.root().to_path_buf();
        let environment = self.environment.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = fetch(&config, &root, &environment, &query);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.elastic.job = Some(rx);
    }

    pub(super) fn poll_elasticsearch(&mut self) {
        self.sync_elastic_environment();
        let Some(result) = self
            .elastic
            .job
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(value) => Some(value),
                Err(TryRecvError::Disconnected) => {
                    Some(Err(t!("elasticsearch.error.job_lost").into_owned()))
                }
                Err(TryRecvError::Empty) => None,
            })
        else {
            return;
        };
        self.elastic.job = None;
        self.elastic.result = result
            .unwrap_or_else(|error| t!("elasticsearch.error.prefixed", error = error).into_owned());
        self.dock = Some(Dock::Elasticsearch);
    }

    pub(super) fn execute_elastic_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else {
            return;
        };
        if tab.relative.extension().and_then(|e| e.to_str()) != Some("es") {
            return;
        }
        self.start_elastic(ctx, tab.text.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn secret_is_bound_to_origin() {
        let stored = serde_json::to_string(&BoundSecret {
            origin: origin("https://es.example.com:9200/x").unwrap(),
            secret: "s3".into(),
        })
        .unwrap();
        assert_eq!(
            unbind_secret(&stored, "https://es.example.com:9200/other").unwrap(),
            "s3"
        );
        assert!(
            unbind_secret(&stored, "https://evil.example.com:9200")
                .unwrap_err()
                .contains("changed")
        );
        assert!(unbind_secret(&stored, "http://es.example.com:9200").is_err());
        assert!(
            unbind_secret("plain-old-secret", "https://es.example.com")
                .unwrap_err()
                .contains("again")
        );
    }

    #[test]
    fn credentials_over_plain_http_need_loopback() {
        for ok in [
            "http://localhost:9200",
            "http://127.0.0.5",
            "http://[::1]:9200",
            "https://es.example.com",
        ] {
            assert!(
                check_transport(&url::Url::parse(ok).unwrap()).is_ok(),
                "{ok}"
            );
        }
        for bad in ["http://es.example.com", "http://10.0.0.1:9200"] {
            assert!(
                check_transport(&url::Url::parse(bad).unwrap()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn query_format_and_endpoint_stay_on_configured_server() {
        let (method, path, body) =
            parse_query("# opis\nPOST /products/_search?size=2\n{\"query\":{}}").unwrap();
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(body, "{\"query\":{}}");
        assert_eq!(
            endpoint("https://example.test/elastic", &path)
                .unwrap()
                .as_str(),
            "https://example.test/elastic/products/_search?size=2"
        );
        for path in [
            "//evil.test/path",
            "/../admin",
            "/%2e%2e/admin",
            "https://evil.test",
        ] {
            assert!(endpoint("https://example.test", path).is_err(), "{path}");
        }
        assert!(endpoint("https://user:password@example.test", "/").is_err());
        assert!(parse_query("GET /a\n###\nDELETE /b").is_err());
    }

    #[test]
    fn curl_exports_the_request_with_auth_placeholders_and_shell_quoting() -> Result<(), String> {
        let config = Config {
            url: "http://localhost:9200/prefix".into(),
            auth: Auth::ApiKey,
            ..Config::default()
        };
        let command = curl(
            &config,
            &reqwest::Method::POST,
            "/test/_search",
            r#"{"value":"it's $(literal)"}"#,
        )?;
        assert!(command.contains("'http://localhost:9200/prefix/test/_search'"));
        assert!(command.contains(r#"${ES_API_KEY:?"set ES_API_KEY"}"#));
        assert!(command.contains(r#"it'"'"'s $(literal)"#));
        assert!(curl(&config, &reqwest::Method::GET, "//elsewhere", "").is_err());
        Ok(())
    }

    #[test]
    fn configuration_does_not_serialize_secrets() {
        let config = Config {
            url: "http://localhost:9200".into(),
            username: "elastic".into(),
            auth: Auth::Basic,
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(!json.contains("password"));
        assert!(!json.contains("secret"));
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), config);
    }

    #[test]
    fn indices_and_queries_use_real_http_and_preserve_status() -> io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let server = std::thread::spawn(move || {
            for (expected, status, body) in [
                (
                    "GET /_cat/indices?format=json&h=index,docs.count",
                    "200 OK",
                    r#"[{"index":"products","docs.count":"42"}]"#,
                ),
                (
                    "GET /products/_mapping",
                    "403 Forbidden",
                    r#"{"error":"forbidden"}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0; 4096];
                let count = stream.read(&mut bytes).unwrap();
                let received = String::from_utf8_lossy(&bytes[..count]);
                assert!(received.starts_with(expected), "{received}");
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let config = Config {
            url: format!("http://{address}"),
            ..Config::default()
        };
        let indices = fetch(
            &config,
            Path::new("."),
            "Local",
            "GET /_cat/indices?format=json&h=index,docs.count",
        )
        .unwrap();
        assert!(indices.starts_with("HTTP 200"));
        assert!(indices.contains("products"));
        assert!(indices.contains("42"));

        let response = fetch(&config, Path::new("."), "Local", "GET /products/_mapping").unwrap();
        assert!(response.starts_with("HTTP 403"));
        assert!(response.contains("forbidden"));

        server.join().unwrap();
        Ok(())
    }

    #[test]
    #[ignore = "requires an isolated unauthenticated Elasticsearch cluster"]
    fn real_cluster_document_lifecycle() {
        let config = Config {
            url: std::env::var("NERUVIK_TEST_ELASTICSEARCH_URL")
                .expect("set NERUVIK_TEST_ELASTICSEARCH_URL"),
            ..Config::default()
        };
        let index = format!("neruvik-test-{}", std::process::id());
        let send = |method, path: &str, body| request(&config, None, method, path, body).unwrap();
        let (status, _) = send(reqwest::Method::PUT, &format!("/{index}"), "{}");
        assert_eq!(status, 200);
        let (status, _) = send(
            reqwest::Method::PUT,
            &format!("/{index}/_create/hello%20world?refresh=true&routing=tenant"),
            r#"{"title":"first"}"#,
        );
        assert_eq!(status, 201);
        let (status, body) = send(
            reqwest::Method::POST,
            &format!("/{index}/_search"),
            r#"{"query":{"match_all":{}},"seq_no_primary_term":true,"stored_fields":["_routing"],"_source":true}"#,
        );
        assert_eq!(status, 200);
        let data: Value = serde_json::from_str(&body).unwrap();
        let hit = &data["hits"]["hits"][0];
        assert_eq!(hit["_id"], "hello world");
        assert!(hit["_routing"] == "tenant" || hit["fields"]["_routing"][0] == "tenant");
        assert_eq!(hit["_source"]["title"], "first");
        let seq = hit["_seq_no"].as_i64().unwrap();
        let term = hit["_primary_term"].as_i64().unwrap();
        let path = format!(
            "/{index}/_doc/hello%20world?if_seq_no={seq}&if_primary_term={term}&routing=tenant"
        );
        assert_eq!(
            send(reqwest::Method::PUT, &path, r#"{"title":"second"}"#).0,
            200
        );
        assert_eq!(send(reqwest::Method::DELETE, &path, "").0, 409);
        assert_eq!(
            send(reqwest::Method::DELETE, &format!("/{index}"), "").0,
            200
        );
    }

    #[test]
    #[ignore = "requires a running unauthenticated Elasticsearch cluster"]
    fn real_cluster_lists_indices_and_returns_health() {
        let config = Config {
            url: std::env::var("NERUVIK_TEST_ELASTICSEARCH_URL")
                .expect("set NERUVIK_TEST_ELASTICSEARCH_URL"),
            ..Config::default()
        };
        let indices = fetch(
            &config,
            Path::new("."),
            "Local",
            "GET /_cat/indices?format=json",
        )
        .unwrap();
        assert!(indices.starts_with("HTTP 200"));
        let response = fetch(&config, Path::new("."), "Local", "GET /_cluster/health").unwrap();
        assert!(response.starts_with("HTTP 200"), "{response}");
        assert!(response.contains("cluster_name"), "{response}");
    }
}
