use super::*;
use serde::{Deserialize, Serialize};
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
    draft: Config,
    secret: String,
    indices: Vec<(String, String)>,
    message: String,
    pub(super) result: String,
    job: Option<Receiver<(String, Result<Outcome, String>)>>,
}

enum Outcome {
    Indices(Vec<(String, String)>),
    Response(String),
}

pub(super) fn endpoint(base: &str, path: &str) -> Result<url::Url, String> {
    let mut url =
        url::Url::parse(base.trim()).map_err(|_| "Nieprawidłowy adres klastra".to_owned())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Podaj adres HTTP(S) bez loginu, hasła, parametrów i fragmentu".into());
    }
    if !path.starts_with('/') || path.starts_with("//") || path.contains('#') || path.contains('\\')
    {
        return Err("Ścieżka zapytania musi zaczynać się od /".into());
    }
    let prefix = url.path().trim_end_matches('/').to_owned();
    let (path, query) = path
        .split_once('?')
        .map_or((path, None), |(p, q)| (p, Some(q)));
    if path
        .split('/')
        .any(|part| matches!(part, "." | "..") || part.to_ascii_lowercase().contains("%2e"))
    {
        return Err("Niedozwolony segment ścieżki".into());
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
        .ok_or("Wpisz np. GET /_cluster/health")?;
    let mut parts = header.split_whitespace();
    let method = match parts.next().unwrap_or_default() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "DELETE" => reqwest::Method::DELETE,
        "HEAD" => reqwest::Method::HEAD,
        _ => return Err("Obsługiwane metody: GET, POST, PUT, DELETE, HEAD".into()),
    };
    let path = parts.next().ok_or("Brak ścieżki zapytania")?;
    if parts.next().is_some() {
        return Err("Pierwszy wiersz powinien mieć postać METODA /ścieżka".into());
    }
    let body = lines.collect::<Vec<_>>().join("\n");
    if body
        .lines()
        .any(|line| line.trim_start().starts_with("###"))
    {
        return Err("Plik .es może zawierać tylko jedno zapytanie".into());
    }
    Ok((method, path.to_owned(), body))
}

pub(super) fn entry(root: &Path, environment: &str) -> Result<keyring::Entry, String> {
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        return Err("Systemowy magazyn poświadczeń jest obsługiwany na macOS i Windows".into());
    }
    keyring::Entry::new(
        "Kern Elasticsearch",
        &format!("{}::{environment}", root.display()),
    )
    .map_err(|e| format!("Magazyn poświadczeń: {e}"))
}

pub(super) fn request(
    config: &Config,
    secret: Option<&str>,
    method: reqwest::Method,
    path: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let url = endpoint(&config.url, path)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Klient HTTP: {e}"))?;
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
            )
        }
    }
    if !body.trim().is_empty() {
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_owned());
    }
    let response = request
        .send()
        .map_err(|e| format!("Połączenie: {}", e.without_url()))?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Odczyt odpowiedzi: {e}"))?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err("Odpowiedź przekracza limit 2 MiB".into());
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let formatted = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or(text);
    Ok((status, formatted))
}

fn fetch(
    config: &Config,
    root: &Path,
    environment: &str,
    query: Option<&str>,
) -> Result<Outcome, String> {
    let secret = if config.auth == Auth::None {
        None
    } else {
        Some(entry(root, environment)?.get_password().map_err(|_| {
            "Brak dostępu do poświadczeń. Zapisz je w panelu Elasticsearch.".to_owned()
        })?)
    };
    if let Some(query) = query {
        let (method, path, body) = parse_query(query)?;
        let (status, response) = request(config, secret.as_deref(), method, &path, &body)?;
        Ok(Outcome::Response(format!("HTTP {status}\n\n{response}")))
    } else {
        let (status, response) = request(
            config,
            secret.as_deref(),
            reqwest::Method::GET,
            "/_cat/indices?format=json&h=index,docs.count",
            "",
        )?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}: {response}"));
        }
        let values: Vec<Value> =
            serde_json::from_str(&response).map_err(|e| format!("Lista indeksów: {e}"))?;
        Ok(Outcome::Indices(
            values
                .into_iter()
                .filter_map(|v| {
                    Some((
                        v["index"].as_str()?.to_owned(),
                        v["docs.count"].as_str().unwrap_or("?").to_owned(),
                    ))
                })
                .collect(),
        ))
    }
}

impl App {
    fn sync_elastic_environment(&mut self) {
        if self.elastic.environment != self.environment {
            self.elastic = Panel {
                environment: self.environment.clone(),
                draft: self
                    .workspace
                    .as_ref()
                    .and_then(|w| w.settings.elasticsearch.get(&self.environment))
                    .cloned()
                    .unwrap_or_default(),
                ..Panel::default()
            };
        }
    }

    fn start_elastic(&mut self, ctx: &Context, query: Option<String>) {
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
            self.elastic.message = "Zapisz konfigurację klastra dla środowiska.".into();
            self.sidebar = Sidebar::Elasticsearch;
            self.sidebar_open = true;
            return;
        };
        let root = workspace.root().to_path_buf();
        let environment = self.environment.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = fetch(&config, &root, &environment, query.as_deref());
            let _ = tx.send((environment, result));
            ctx.request_repaint();
        });
        self.elastic.job = Some(rx);
        self.elastic.message = "Łączenie…".into();
    }

    pub(super) fn poll_elasticsearch(&mut self) {
        self.sync_elastic_environment();
        let Some(result) = self
            .elastic
            .job
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(value) => Some(value),
                Err(TryRecvError::Disconnected) => Some((
                    self.environment.clone(),
                    Err("Zadanie Elasticsearch zakończyło się bez wyniku".into()),
                )),
                Err(TryRecvError::Empty) => None,
            })
        else {
            return;
        };
        self.elastic.job = None;
        if result.0 != self.environment {
            return;
        }
        match result.1 {
            Ok(Outcome::Indices(indices)) => {
                self.elastic.message = format!("Indeksy: {}", indices.len());
                self.elastic.indices = indices;
            }
            Ok(Outcome::Response(response)) => {
                self.elastic.message = "Zapytanie zakończone.".into();
                self.elastic.result = response;
                self.dock = Some(Dock::Elasticsearch);
            }
            Err(error) => {
                self.elastic.message = error.clone();
                self.elastic.result = format!("Elasticsearch: {error}");
                self.dock = Some(Dock::Elasticsearch);
            }
        }
    }

    pub(super) fn execute_elastic_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else {
            return;
        };
        if tab.relative.extension().and_then(|e| e.to_str()) != Some("es") {
            return;
        }
        self.start_elastic(ctx, Some(tab.text.clone()));
    }

    pub(super) fn elastic_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        self.sync_elastic_environment();
        ui.heading("Elasticsearch");
        if self.workspace.is_none() {
            ui.label("Otwórz projekt.");
            return;
        }
        ui.label(format!("Środowisko: {}", self.environment));
        ui.label("Adres klastra");
        ui.add(
            egui::TextEdit::singleline(&mut self.elastic.draft.url)
                .hint_text("http://localhost:9200"),
        );
        egui::ComboBox::from_id_salt("elastic-auth")
            .selected_text(match self.elastic.draft.auth {
                Auth::None => "Bez uwierzytelnienia",
                Auth::Basic => "Login i hasło",
                Auth::ApiKey => "Klucz API",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.elastic.draft.auth,
                    Auth::None,
                    "Bez uwierzytelnienia",
                );
                ui.selectable_value(&mut self.elastic.draft.auth, Auth::Basic, "Login i hasło");
                ui.selectable_value(&mut self.elastic.draft.auth, Auth::ApiKey, "Klucz API");
            });
        if self.elastic.draft.auth == Auth::Basic {
            ui.add(egui::TextEdit::singleline(&mut self.elastic.draft.username).hint_text("Login"));
        }
        if self.elastic.draft.auth != Auth::None {
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic.secret)
                    .password(true)
                    .hint_text("Nowe hasło lub klucz API"),
            );
        }
        if ui
            .add_enabled(
                self.elastic.job.is_none(),
                egui::Button::new("Zapisz konfigurację"),
            )
            .clicked()
        {
            let result = (|| -> Result<(), String> {
                endpoint(&self.elastic.draft.url, "/")?;
                if self.elastic.draft.auth == Auth::Basic
                    && self.elastic.draft.username.trim().is_empty()
                {
                    return Err("Podaj login".into());
                }
                let workspace = self.workspace.as_mut().ok_or("Otwórz projekt")?;
                if self.elastic.draft.auth != Auth::None && !self.elastic.secret.is_empty() {
                    entry(workspace.root(), &self.environment)?
                        .set_password(&self.elastic.secret)
                        .map_err(|e| format!("Magazyn poświadczeń: {e}"))?;
                    self.elastic.secret.clear();
                }
                let mut settings = workspace.settings.clone();
                settings
                    .elasticsearch
                    .insert(self.environment.clone(), self.elastic.draft.clone());
                workspace::write_json(&workspace.root().join(".kern/config.json"), &settings)
                    .map_err(|e| format!("Zapis konfiguracji: {e}"))?;
                workspace.settings = settings;
                Ok(())
            })();
            self.elastic.message = result
                .err()
                .unwrap_or_else(|| "Zapisano konfigurację.".into());
            self.elastic.indices.clear();
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.elastic.job.is_none(),
                    egui::Button::new("Odśwież indeksy"),
                )
                .clicked()
            {
                self.start_elastic(ctx, None);
            }
            if self.elastic.job.is_some() {
                ui.spinner();
            }
        });
        if !self.elastic.message.is_empty() {
            ui.label(&self.elastic.message);
        }
        ui.separator();
        ui.label(RichText::new("Zapytania").strong());
        for (label, file, content) in [
            (
                "Lista indeksów",
                "indices.es",
                "GET /_cat/indices?format=json\n",
            ),
            ("Mapping", "mapping.es", "GET /_mapping\n"),
            ("Stan klastra", "health.es", "GET /_cluster/health\n"),
        ] {
            if ui.button(label).clicked() {
                self.open_elastic_example(file, content);
            }
        }
        ui.separator();
        ui.label(RichText::new(format!("Indeksy · {}", self.elastic.indices.len())).strong());
        egui::ScrollArea::vertical()
            .id_salt("elastic-indices")
            .show(ui, |ui| {
                for (index, count) in &self.elastic.indices {
                    ui.label(format!("{index}  ·  {count} dokumentów"));
                }
            });
    }

    fn open_elastic_example(&mut self, file: &str, content: &str) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let relative = Path::new(".kern/elasticsearch").join(file);
        let path = workspace.root().join(&relative);
        let result = (|| -> io::Result<()> {
            use std::io::Write;
            let directory = path
                .parent()
                .ok_or_else(|| io::Error::other("Brak katalogu zapytań"))?;
            match fs::symlink_metadata(directory) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(io::Error::other(
                        "Katalog zapytań musi być zwykłym katalogiem",
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(directory)?,
                Err(error) => return Err(error),
            }
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut file) => file.write_all(content.as_bytes()),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                Err(error) => Err(error),
            }
        })();
        match result {
            Ok(()) => self.open_tab(&relative),
            Err(error) => self.elastic.message = format!("Nie można utworzyć zapytania: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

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
        match fetch(&config, Path::new("."), "Local", None).unwrap() {
            Outcome::Indices(indices) => {
                assert_eq!(indices, vec![("products".into(), "42".into())])
            }
            _ => panic!("expected indices"),
        }
        match fetch(
            &config,
            Path::new("."),
            "Local",
            Some("GET /products/_mapping"),
        )
        .unwrap()
        {
            Outcome::Response(result) => {
                assert!(result.contains("HTTP 403"));
                assert!(result.contains("forbidden"));
            }
            _ => panic!("expected response"),
        }
        server.join().unwrap();
        Ok(())
    }

    #[test]
    #[ignore = "requires an isolated unauthenticated Elasticsearch cluster"]
    fn real_cluster_document_lifecycle() {
        let config = Config {
            url: std::env::var("KERN_TEST_ELASTICSEARCH_URL")
                .expect("set KERN_TEST_ELASTICSEARCH_URL"),
            ..Config::default()
        };
        let index = format!("kern-test-{}", std::process::id());
        let send = |method, path: &str, body| request(&config, None, method, path, body).unwrap();
        let (status, _) = send(reqwest::Method::PUT, &format!("/{index}"), "{}");
        assert_eq!(status, 200);
        let (status, _) = send(
            reqwest::Method::PUT,
            &format!("/{index}/_create/hello%20world?refresh=true"),
            r#"{"title":"first"}"#,
        );
        assert_eq!(status, 201);
        let (status, body) = send(
            reqwest::Method::POST,
            &format!("/{index}/_search"),
            r#"{"query":{"match_all":{}},"seq_no_primary_term":true}"#,
        );
        assert_eq!(status, 200);
        let data: Value = serde_json::from_str(&body).unwrap();
        let hit = &data["hits"]["hits"][0];
        assert_eq!(hit["_id"], "hello world");
        let seq = hit["_seq_no"].as_i64().unwrap();
        let term = hit["_primary_term"].as_i64().unwrap();
        let path = format!("/{index}/_doc/hello%20world?if_seq_no={seq}&if_primary_term={term}");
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
            url: std::env::var("KERN_TEST_ELASTICSEARCH_URL")
                .expect("set KERN_TEST_ELASTICSEARCH_URL"),
            ..Config::default()
        };
        assert!(matches!(
            fetch(&config, Path::new("."), "Local", None),
            Ok(Outcome::Indices(_))
        ));
        match fetch(
            &config,
            Path::new("."),
            "Local",
            Some("GET /_cluster/health"),
        )
        .unwrap()
        {
            Outcome::Response(result) => {
                assert!(result.starts_with("HTTP 200"), "{result}");
                assert!(result.contains("cluster_name"), "{result}");
            }
            _ => panic!("expected response"),
        }
    }
}
