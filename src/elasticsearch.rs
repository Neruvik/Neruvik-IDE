use super::{App, Context, Dock, Path, Receiver, TryRecvError, credentials, mpsc};
use serde::{Deserialize, Serialize};

use neruvik_plugin_api::Execute;
use neruvik_plugin_api::elastic::request_body;
pub(super) use neruvik_plugin_api::elastic::{
    Auth, Config, HttpResponse, check_transport, endpoint, parse_query,
};
pub(super) use neruvik_plugin_host::Client;
use neruvik_plugin_host::Error;

pub(super) fn request_with_headers(
    client: &Client,
    config: &Config,
    secret: Option<&str>,
    method: &reqwest::Method,
    path: &str,
    body: &str,
) -> Result<HttpResponse, String> {
    client
        .execute(
            &Execute::new(config, secret, method, path, body),
            &rust_i18n::locale(),
        )
        .map_err(plugin_error)
}

pub(super) fn request(
    client: &Client,
    config: &Config,
    secret: Option<&str>,
    method: &reqwest::Method,
    path: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let response = request_with_headers(client, config, secret, method, path, body)?;
    Ok((response.code, response.body))
}

pub(super) fn plugin_error(error: Error) -> String {
    let key = match error {
        Error::Disabled => "elastic_plugin.disabled",
        Error::Stopped => "elastic_plugin.stopped",
        Error::Stopping => "elastic_plugin.stopping",
        Error::Missing => "elastic_plugin.missing",
        Error::Installation => "elastic_plugin.installation",
        Error::Incompatible => "elastic_plugin.incompatible",
        Error::Manifest(error) => return crate::native_plugins::manifest_error(error),
        Error::StaleView => "es.connecting",
        Error::Startup => "elastic_plugin.startup_failed",
        Error::Failed => "elastic_plugin.failed",
        Error::Busy => "elastic_plugin.busy",
        Error::Oversized => "elastic_plugin.oversized",
        Error::Timeout => "elastic_plugin.timeout",
        Error::OutcomeUnknown => "elastic_plugin.outcome_unknown",
        Error::Backend(message) => return message,
    };
    t!(key).into_owned()
}

#[cfg(test)]
pub(super) fn test_host() -> neruvik_plugin_host::Host {
    let directory = std::env::var_os("NERUVIK_TEST_ELASTIC_PLUGIN_DIR")
        .expect("set NERUVIK_TEST_ELASTIC_PLUGIN_DIR to a trusted staged install");
    neruvik_plugin_host::Host::installed_at(std::path::PathBuf::from(directory))
}

#[cfg(test)]
use serde_json::Value;
#[derive(Default)]
pub struct Panel {
    environment: String,
    pub(super) result: String,
    job: Option<Receiver<Result<String, String>>>,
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

pub(super) fn restore_ca_files(
    settings: &mut crate::workspace::Settings,
    trust: &crate::trust::Project,
) {
    for (environment, config) in &mut settings.elasticsearch {
        if let Some(ca) = trust.elastic_ca.get(environment)
            && origin(&config.url).as_ref() == Ok(&ca.origin)
        {
            config.ca_file.clone_from(&ca.path);
        }
    }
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
    if let Some(path) = config.ca_path(&url)? {
        command.push_str(" --cacert ");
        command.push_str(&quote(path));
    }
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

fn fetch(
    client: &Client,
    config: &Config,
    root: &Path,
    environment: &str,
    query: &str,
) -> Result<String, String> {
    let (method, path, body) = parse_query(query)?;
    let secret = read_secret(config, root, environment)?;
    let (status, response) = request(client, config, secret.as_deref(), &method, &path, &body)?;
    Ok(format!("HTTP {status}\n\n{response}"))
}

impl App {
    pub(super) fn elastic_plugin_ui(&mut self, ui: &mut egui::Ui) {
        use neruvik_plugin_host::Status;

        self.elastic_host.inspect();
        let status = self.elastic_host.status();
        let mut enabled = self.preferences.elasticsearch_enabled;
        if ui
            .checkbox(&mut enabled, t!("elastic_plugin.enable"))
            .changed()
        {
            self.note_pending_elastic_write();
            self.preferences.elasticsearch_enabled = enabled;
            self.elastic_host.set_enabled(enabled);
            if !enabled {
                self.close_tool(crate::tools::Tool::Elasticsearch);
                self.elastic = Panel::default();
                if self.dock == Some(Dock::Elasticsearch) {
                    self.dock = None;
                }
            }
        }
        if matches!(
            status,
            Status::Starting | Status::Stopping | Status::Idle { version: None }
        ) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        ui.label(match &status {
            Status::Disabled => t!("elastic_plugin.disabled").into_owned(),
            Status::Stopped => t!("elastic_plugin.stopped").into_owned(),
            Status::Idle { version: None } => t!("elastic_plugin.checking").into_owned(),
            Status::Idle { version: Some(_) } => t!("elastic_plugin.idle").into_owned(),
            Status::Starting => t!("elastic_plugin.starting").into_owned(),
            Status::Running { .. } => t!("elastic_plugin.running").into_owned(),
            Status::Stopping => t!("elastic_plugin.stopping").into_owned(),
            Status::Failed(error) => plugin_error(error.clone()),
        });
        match &status {
            Status::Idle {
                version: Some(version),
            } => {
                ui.label(format!("v{version}"));
            }
            Status::Running { version, pid } => {
                ui.label(format!("v{version} · PID {pid}"));
            }
            _ => {}
        }
        if enabled {
            ui.horizontal_wrapped(|ui| {
                let can_stop = matches!(
                    status,
                    Status::Running { .. } | Status::Starting | Status::Idle { .. }
                );
                let can_restart = status != Status::Stopping;
                if ui
                    .add_enabled(can_stop, egui::Button::new(t!("elastic_plugin.stop")))
                    .clicked()
                {
                    self.note_pending_elastic_write();
                    self.elastic_host.stop();
                }
                if ui
                    .add_enabled(can_restart, egui::Button::new(t!("elastic_plugin.restart")))
                    .clicked()
                {
                    self.note_pending_elastic_write();
                    self.elastic_host.restart();
                }
            });
        }
    }

    fn note_pending_elastic_write(&mut self) {
        if self.elastic_host.pending_write() {
            self.status = plugin_error(Error::OutcomeUnknown);
        }
    }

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
        if !self.preferences.elasticsearch_enabled || self.elastic.job.is_some() {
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
        let client = self.elastic_host.client();
        std::thread::spawn(move || {
            let result = fetch(&client, &config, &root, &environment, &query);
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

    #[test]
    fn only_local_trust_can_supply_a_ca_for_the_same_environment_and_origin() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("my CA.pem").display().to_string();
        let mut settings = crate::workspace::Settings::default();
        let config: Config = serde_json::from_str(
            r#"{"url":"https://example.test:9200","ca_file":"untrusted.pem"}"#,
        )?;
        assert_eq!(config.ca_file, "");
        settings
            .elasticsearch
            .insert("Local".into(), config.clone());
        settings.elasticsearch.insert("Other".into(), config);
        let mut trust = crate::trust::Project::default();
        trust.elastic_ca.insert(
            "Local".into(),
            crate::trust::ElasticCa {
                origin: "https://example.test:9200".into(),
                path: path.clone(),
            },
        );
        let store = dir.path().join("trust.json");
        crate::trust::save(&store, dir.path(), &trust)?;
        let restored = crate::trust::load(Some(&store), dir.path());
        restore_ca_files(&mut settings, &restored);
        assert_eq!(settings.elasticsearch["Other"].ca_file, "");
        let local = &settings.elasticsearch["Local"];
        assert_eq!(local.ca_file, path);
        assert!(!serde_json::to_string(local)?.contains("ca_file"));
        assert!(
            curl(local, &reqwest::Method::GET, "/", "")
                .unwrap()
                .contains(&format!("--cacert '{path}'"))
        );
        let mut reopened: crate::workspace::Settings =
            serde_json::from_str(&serde_json::to_string(&settings)?)?;
        reopened.elasticsearch.get_mut("Local").unwrap().url = "https://elsewhere.test".into();
        restore_ca_files(&mut reopened, &restored);
        assert_eq!(reopened.elasticsearch["Local"].ca_file, "");
        Ok(())
    }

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
            ..Config::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(!json.contains("password"));
        assert!(!json.contains("secret"));
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), config);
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
        let host = test_host();
        let client = host.client();
        let send = |method, path: &str, body| {
            request(&client, &config, None, &method, path, body).unwrap()
        };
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
        let host = test_host();
        let client = host.client();
        let indices = fetch(
            &client,
            &config,
            Path::new("."),
            "Local",
            "GET /_cat/indices?format=json",
        )
        .unwrap();
        assert!(indices.starts_with("HTTP 200"));
        let response = fetch(
            &client,
            &config,
            Path::new("."),
            "Local",
            "GET /_cluster/health",
        )
        .unwrap();
        assert!(response.starts_with("HTTP 200"), "{response}");
        assert!(response.contains("cluster_name"), "{response}");
    }
}
