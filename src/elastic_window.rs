use super::*;
use crate::elasticsearch::{self, Auth};

type RequestResult = Result<(u16, String, u128), String>;

#[derive(Clone, Copy, PartialEq, Default)]
enum Page {
    #[default]
    Overview,
    Indices,
    Documents,
    Rest,
    Settings,
}

pub struct Window {
    open: bool,
    environment: String,
    page: Page,
    draft: elasticsearch::Config,
    secret: String,
    query: String,
    query_name: String,
    response: String,
    status: String,
    data: Value,
    index: String,
    filter: String,
    alias: String,
    search_json: bool,
    field_filter: String,
    field_value: String,
    search_page: usize,
    columns: Vec<String>,
    document: String,
    document_id: String,
    selected_index: String,
    seq: Option<(i64, i64)>,
    pending: Option<String>,
    pending_target: String,
    job: Option<Receiver<RequestResult>>,
    mode: String,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            open: false,
            environment: String::new(),
            page: Page::Overview,
            draft: elasticsearch::Config::default(),
            secret: String::new(),
            query: "GET /_cluster/health".into(),
            query_name: String::new(),
            response: String::new(),
            status: String::new(),
            data: Value::Null,
            index: String::new(),
            filter: String::new(),
            alias: String::new(),
            search_json: false,
            field_filter: String::new(),
            field_value: String::new(),
            search_page: 0,
            columns: Vec::new(),
            document: "{}".into(),
            document_id: String::new(),
            selected_index: String::new(),
            seq: None,
            pending: None,
            pending_target: String::new(),
            job: None,
            mode: String::new(),
        }
    }
}

impl App {
    pub(super) fn open_elastic_window(&mut self, ctx: &Context) {
        if !self.elastic_window.open {
            self.elastic_window = elastic_window::Window::default();
            self.elastic_window.environment = self.environment.clone();
            self.elastic_window.draft = self
                .workspace
                .as_ref()
                .and_then(|w| w.settings.elasticsearch.get(&self.environment))
                .cloned()
                .unwrap_or_default();
        }
        self.elastic_window.open = true;
        ctx.send_viewport_cmd_to(
            egui::ViewportId::from_hash_of("elastic-window"),
            egui::ViewportCommand::Focus,
        );
    }

    fn elastic_window_request(
        &mut self,
        ctx: &Context,
        method: reqwest::Method,
        path: String,
        body: String,
        mode: &str,
    ) {
        let window = &mut self.elastic_window;
        if window.job.is_some() {
            return;
        }
        let Some(workspace) = &self.workspace else {
            return;
        };
        let Some(config) = workspace
            .settings
            .elasticsearch
            .get(&window.environment)
            .cloned()
        else {
            window.status = "Skonfiguruj połączenie w ustawieniach.".into();
            return;
        };
        let root = workspace.root().to_path_buf();
        let environment = window.environment.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let result = (|| {
                let secret = if config.auth == Auth::None {
                    None
                } else {
                    Some(
                        elasticsearch::entry(&root, &environment)?
                            .get_password()
                            .map_err(|_| "Brak dostępu do poświadczeń".to_owned())?,
                    )
                };
                let (status, response) =
                    elasticsearch::request(&config, secret.as_deref(), method, &path, &body)?;
                Ok((status, response, start.elapsed().as_millis()))
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        window.mode = mode.to_owned();
        window.job = Some(rx);
        window.status = "Łączenie…".into();
    }

    fn elastic_window_poll(&mut self) {
        let w = &mut self.elastic_window;
        let Some(result) = w.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => {
                Some(Err("Zadanie zakończyło się bez wyniku".into()))
            }
            Err(TryRecvError::Empty) => None,
        }) else {
            return;
        };
        w.job = None;
        match result {
            Ok((code, body, elapsed)) => {
                w.status = format!("HTTP {code} · {elapsed} ms");
                w.response = body.clone();
                if (200..300).contains(&code) && w.mode != "rest" {
                    match serde_json::from_str::<Value>(&body) {
                        Ok(value) => {
                            if w.mode == "documents" && w.columns.is_empty() {
                                if let Some(fields) =
                                    value["hits"]["hits"][0]["_source"].as_object()
                                {
                                    w.columns = fields.keys().take(4).cloned().collect();
                                }
                            }
                            w.data = value;
                        }
                        Err(error) => w.status = format!("Nieprawidłowa odpowiedź JSON: {error}"),
                    }
                }
            }
            Err(error) => w.status = error,
        }
    }

    pub(super) fn show_elastic_window(&mut self, ctx: &Context) {
        if !self.elastic_window.open {
            return;
        }
        self.elastic_window_poll();
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("elastic-window"),
            egui::ViewportBuilder::default()
                .with_title("Kern · Elasticsearch")
                .with_inner_size([1100.0, 720.0])
                .with_min_inner_size([750.0, 500.0]),
            |ctx, class| {
                if ctx.input(|i| i.viewport().close_requested()) {
                    self.elastic_window.open = false;
                }
                if class == egui::ViewportClass::Embedded {
                    egui::Window::new("Elasticsearch")
                        .show(ctx, |ui| self.elastic_window_ui(ui, ctx));
                } else {
                    egui::CentralPanel::default().show(ctx, |ui| self.elastic_window_ui(ui, ctx));
                }
            },
        );
    }

    fn elastic_window_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let environments = workspace.settings.environment_names();
        let mut selected = self.elastic_window.environment.clone();
        ui.horizontal(|ui| {
            ui.heading("Elasticsearch");
            ui.add_space(20.0);
            egui::ComboBox::from_id_salt("elastic-window-environment")
                .selected_text(&selected)
                .show_ui(ui, |ui| {
                    for name in &environments {
                        ui.selectable_value(&mut selected, name.clone(), name);
                    }
                });
            if self.elastic_window.job.is_some() {
                ui.spinner();
            }
            ui.label(&self.elastic_window.status);
        });
        if selected != self.elastic_window.environment {
            let config = workspace
                .settings
                .elasticsearch
                .get(&selected)
                .cloned()
                .unwrap_or_default();
            let open = self.elastic_window.open;
            self.elastic_window = Window {
                open,
                environment: selected,
                draft: config,
                ..Window::default()
            };
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            for (page, label) in [
                (Page::Overview, "Przegląd"),
                (Page::Indices, "Indeksy"),
                (Page::Documents, "Dokumenty"),
                (Page::Rest, "REST"),
                (Page::Settings, "Połączenie"),
            ] {
                if ui
                    .add_enabled(
                        self.elastic_window.job.is_none(),
                        egui::Button::new(label).selected(self.elastic_window.page == page),
                    )
                    .clicked()
                {
                    self.elastic_window.pending = None;
                    self.elastic_window.page = page;
                    self.elastic_window.data = Value::Null;
                }
            }
        });
        ui.separator();
        if self.elastic_window.status.starts_with("HTTP 4")
            || self.elastic_window.status.starts_with("HTTP 5")
        {
            egui::CollapsingHeader::new("Szczegóły błędu")
                .default_open(true)
                .show(ui, |ui| {
                    ui.label(&self.elastic_window.response);
                });
        }
        match self.elastic_window.page {
            Page::Settings => self.elastic_connection_ui(ui),
            Page::Overview => self.elastic_overview_ui(ui, ctx),
            Page::Indices => self.elastic_indices_ui(ui, ctx),
            Page::Documents => self.elastic_documents_ui(ui, ctx),
            Page::Rest => self.elastic_rest_ui(ui, ctx),
        }
    }

    fn elastic_connection_ui(&mut self, ui: &mut Ui) {
        let w = &mut self.elastic_window;
        ui.heading("Połączenie");
        ui.label("Adres klastra");
        ui.text_edit_singleline(&mut w.draft.url);
        egui::ComboBox::from_id_salt("elastic-window-auth")
            .selected_text(format!("{:?}", w.draft.auth))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut w.draft.auth, Auth::None, "Bez uwierzytelnienia");
                ui.selectable_value(&mut w.draft.auth, Auth::Basic, "Login i hasło");
                ui.selectable_value(&mut w.draft.auth, Auth::ApiKey, "Klucz API");
            });
        if w.draft.auth == Auth::Basic {
            ui.add(egui::TextEdit::singleline(&mut w.draft.username).hint_text("Login"));
        }
        if w.draft.auth != Auth::None {
            ui.add(
                egui::TextEdit::singleline(&mut w.secret)
                    .password(true)
                    .hint_text("Hasło lub klucz API"),
            );
        }
        if ui.button("Zapisz połączenie").clicked() {
            let result = (|| -> Result<(), String> {
                elasticsearch::endpoint(&w.draft.url, "/")?;
                if w.draft.auth == Auth::Basic && w.draft.username.trim().is_empty() {
                    return Err("Podaj login".into());
                }
                let workspace = self.workspace.as_mut().ok_or("Otwórz projekt")?;
                if w.draft.auth != Auth::None && !w.secret.is_empty() {
                    elasticsearch::entry(workspace.root(), &w.environment)?
                        .set_password(&w.secret)
                        .map_err(|e| e.to_string())?;
                    w.secret.clear();
                }
                let mut settings = workspace.settings.clone();
                settings
                    .elasticsearch
                    .insert(w.environment.clone(), w.draft.clone());
                workspace::write_json(&workspace.root().join(".kern/config.json"), &settings)
                    .map_err(|e| e.to_string())?;
                workspace.settings = settings;
                Ok(())
            })();
            w.status = result.err().unwrap_or_else(|| "Zapisano połączenie".into());
        }
    }

    fn elastic_overview_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal(|ui| {
            if ui.button("Stan klastra").clicked() {
                self.elastic_window_request(
                    ctx,
                    reqwest::Method::GET,
                    "/_cluster/health".into(),
                    String::new(),
                    "overview",
                );
            }
            if ui.button("Węzły").clicked() {
                self.elastic_window_request(
                    ctx,
                    reqwest::Method::GET,
                    "/_cat/nodes?format=json&h=name,ip,heap.percent,ram.percent,cpu,node.role"
                        .into(),
                    String::new(),
                    "nodes",
                );
            }
            if ui.button("Shardy").clicked() {
                self.elastic_window_request(
                    ctx,
                    reqwest::Method::GET,
                    "/_cat/shards?format=json".into(),
                    String::new(),
                    "shards",
                );
            }
        });
        let data = &self.elastic_window.data;
        if let Some(status) = data["status"].as_str() {
            ui.add_space(12.0);
            let color = match status {
                "green" => Color32::from_rgb(98, 200, 145),
                "yellow" => Color32::from_rgb(235, 190, 90),
                _ => Color32::from_rgb(230, 105, 105),
            };
            ui.horizontal_wrapped(|ui| {
                ui.group(|ui| {
                    ui.label("Stan klastra");
                    ui.label(
                        RichText::new(status.to_uppercase())
                            .color(color)
                            .size(20.0)
                            .strong(),
                    );
                });
                for (title, key) in [
                    ("Klaster", "cluster_name"),
                    ("Węzły", "number_of_nodes"),
                    ("Aktywne shardy", "active_shards"),
                    ("Nieprzydzielone", "unassigned_shards"),
                ] {
                    ui.group(|ui| {
                        ui.label(title);
                        let value = data[key]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| data[key].to_string());
                        ui.label(RichText::new(value).size(20.0).strong());
                    });
                }
            });
        } else {
            show_data(ui, data);
        }
    }

    fn elastic_indices_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut action = None;
        ui.horizontal(|ui| {
            if ui.button("Odśwież").clicked() {
                action = Some((
                    reqwest::Method::GET,
                    "/_cat/indices?format=json&h=health,status,index,docs.count,store.size"
                        .to_owned(),
                    String::new(),
                    "indices",
                ));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.filter)
                    .hint_text("Filtruj indeksy"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.index)
                    .hint_text("Nazwa indeksu"),
            );
            if ui.button("Utwórz").clicked() && safe_index(&self.elastic_window.index) {
                action = Some((
                    reqwest::Method::PUT,
                    format!("/{}", self.elastic_window.index),
                    "{}".into(),
                    "action",
                ));
            }
        });
        ui.horizontal(|ui| {
            for (label, suffix) in [
                ("Mapping", "_mapping"),
                ("Ustawienia", "_settings"),
                ("Aliasy", "_alias"),
                ("Odśwież indeks", "_refresh"),
                ("Otwórz", "_open"),
            ] {
                if ui.button(label).clicked() && safe_index(&self.elastic_window.index) {
                    let method = if suffix == "_refresh" || suffix == "_open" {
                        reqwest::Method::POST
                    } else {
                        reqwest::Method::GET
                    };
                    action = Some((
                        method,
                        format!("/{}/{}", self.elastic_window.index, suffix),
                        String::new(),
                        "detail",
                    ));
                }
            }
            for (label, operation) in [("Zamknij", "close"), ("Usuń", "delete")] {
                if ui.button(label).clicked() && safe_index(&self.elastic_window.index) {
                    self.elastic_window.pending_target = self.elastic_window.index.clone();
                    self.elastic_window.pending = Some(operation.into());
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.elastic_window.alias).hint_text("Alias"));
            for (label, verb) in [("Dodaj alias", "add"), ("Usuń alias", "remove")] {
                if ui.button(label).clicked() && safe_index(&self.elastic_window.index) && safe_index(&self.elastic_window.alias) {
                    let resource = json!({"index":self.elastic_window.index,"alias":self.elastic_window.alias});
                    let item = if verb == "add" { json!({"add": resource}) } else { json!({"remove": resource}) };
                    let body = json!({"actions":[item]}).to_string();
                    action = Some((reqwest::Method::POST, "/_aliases".into(), body, "action"));
                }
            }
        });
        if let Some(operation) = self.elastic_window.pending.clone() {
            ui.group(|ui| {
                ui.label(format!(
                    "{} indeks {} w klastrze {}?",
                    if operation == "delete" {
                        "Usunąć"
                    } else {
                        "Zamknąć"
                    },
                    self.elastic_window.pending_target,
                    self.elastic_window.environment
                ));
                if ui.button("Potwierdź").clicked() {
                    let (method, suffix) = if operation == "delete" {
                        (reqwest::Method::DELETE, "")
                    } else {
                        (reqwest::Method::POST, "/_close")
                    };
                    action = Some((
                        method,
                        format!("/{}{suffix}", self.elastic_window.pending_target),
                        String::new(),
                        "action",
                    ));
                    self.elastic_window.pending = None;
                }
                if ui.button("Anuluj").clicked() {
                    self.elastic_window.pending = None;
                }
            });
        }
        if let Some((method, path, body, mode)) = action {
            self.elastic_window_request(ctx, method, path, body, mode);
        }
        if let Some(items) = self.elastic_window.data.as_array() {
            let mut items = items.clone();
            items.sort_by(|a, b| a["index"].as_str().cmp(&b["index"].as_str()));
            egui::ScrollArea::vertical().show(ui, |ui| {
                for item in items {
                    let name = item["index"].as_str().unwrap_or("");
                    if !name.contains(&self.elastic_window.filter) {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.elastic_window.index == name, name)
                            .clicked()
                        {
                            self.elastic_window.index = name.into();
                        }
                        ui.label(format!(
                            "{}  ·  {} dokumentów  ·  {}",
                            item["health"].as_str().unwrap_or("?"),
                            item["docs.count"].as_str().unwrap_or("?"),
                            item["store.size"].as_str().unwrap_or("?")
                        ));
                    });
                    ui.separator();
                }
            });
        } else {
            show_data(ui, &self.elastic_window.data);
        }
    }

    fn elastic_documents_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut action = None;
        let mut search = false;
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.index)
                    .hint_text("Indeks lub alias"),
            );
            ui.checkbox(&mut self.elastic_window.search_json, "JSON DSL");
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.filter)
                    .hint_text("Szukaj lub JSON query"),
            );
            if ui.button("Szukaj").clicked() {
                self.elastic_window.search_page = 0;
                search = true;
            }
            if ui
                .add_enabled(self.elastic_window.search_page > 0, egui::Button::new("←"))
                .clicked()
            {
                self.elastic_window.search_page -= 1;
                search = true;
            }
            ui.label(format!("Strona {}", self.elastic_window.search_page + 1));
            if ui.button("→").clicked() && self.elastic_window.search_page < 199 {
                self.elastic_window.search_page += 1;
                search = true;
            }
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.field_filter)
                    .hint_text("Pole filtra"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.field_value)
                    .hint_text("Wartość"),
            );
        });
        if search && safe_index(&self.elastic_window.index) {
            let query = if self.elastic_window.search_json {
                serde_json::from_str::<Value>(&self.elastic_window.filter)
                    .map_err(|e| e.to_string())
            } else if self.elastic_window.filter.is_empty() {
                Ok(json!({"match_all": {}}))
            } else {
                Ok(json!({"query_string": {"query": self.elastic_window.filter}}))
            };
            match query {
                Ok(query) => action = Some((reqwest::Method::POST, format!("/{}/_search", self.elastic_window.index), json!({"query":query,"size":50,"from":self.elastic_window.search_page * 50,"seq_no_primary_term":true}).to_string(), "documents")),
                Err(error) => self.elastic_window.status = format!("Błędny JSON: {error}"),
            }
        }
        let hits = self.elastic_window.data["hits"]["hits"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(fields) = hits.first().and_then(|hit| hit["_source"].as_object()) {
            egui::CollapsingHeader::new("Kolumny wyników").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for field in fields.keys() {
                        let mut checked = self.elastic_window.columns.contains(field);
                        if ui.checkbox(&mut checked, field).changed() {
                            if checked {
                                self.elastic_window.columns.push(field.clone());
                            } else {
                                self.elastic_window.columns.retain(|name| name != field);
                            }
                        }
                    }
                });
            });
        }
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .show(ui, |ui| {
                for hit in hits {
                    let id = hit["_id"].as_str().unwrap_or("");
                    let index = hit["_index"].as_str().unwrap_or("");
                    let values = self
                        .elastic_window
                        .columns
                        .iter()
                        .map(|name| format!("{name}: {}", hit["_source"][name]))
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                    if ui
                        .selectable_label(
                            self.elastic_window.document_id == id
                                && self.elastic_window.selected_index == index,
                            format!("{index} / {id}  {values}"),
                        )
                        .clicked()
                    {
                        self.elastic_window.pending = None;
                        self.elastic_window.document_id = id.into();
                        self.elastic_window.selected_index = index.into();
                        self.elastic_window.document =
                            serde_json::to_string_pretty(&hit["_source"]).unwrap_or_default();
                        self.elastic_window.seq = hit["_seq_no"]
                            .as_i64()
                            .zip(hit["_primary_term"].as_i64())
                            .filter(|(s, p)| *s >= 0 && *p > 0);
                    }
                }
            });
        ui.separator();
        ui.label("Dokument JSON");
        ui.add(
            egui::TextEdit::multiline(&mut self.elastic_window.document)
                .font(egui::TextStyle::Monospace)
                .desired_rows(10)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.elastic_window.document_id)
                        .hint_text("ID dokumentu"),
                )
                .changed()
            {
                self.elastic_window.seq = None;
                self.elastic_window.pending = None;
            }
            if ui.button("Dodaj").clicked()
                && safe_index(&self.elastic_window.index)
                && !self.elastic_window.document_id.is_empty()
            {
                action = Some((
                    reqwest::Method::PUT,
                    format!(
                        "/{}/_create/{}",
                        self.elastic_window.index,
                        encode_segment(&self.elastic_window.document_id)
                    ),
                    self.elastic_window.document.clone(),
                    "action",
                ));
            }
            if ui.button("Zapisz wybrany").clicked() {
                if let Some((seq, term)) = self.elastic_window.seq {
                    action = Some((
                        reqwest::Method::PUT,
                        format!(
                            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
                            self.elastic_window.selected_index,
                            encode_segment(&self.elastic_window.document_id)
                        ),
                        self.elastic_window.document.clone(),
                        "action",
                    ));
                } else {
                    self.elastic_window.status =
                        "Wybierz dokument z wersją umożliwiającą bezpieczny zapis.".into();
                }
            }
            if ui.button("Usuń wybrany").clicked() && self.elastic_window.seq.is_some() {
                self.elastic_window.pending = Some("document".into());
            }
        });
        if self.elastic_window.pending.as_deref() == Some("document") {
            ui.label(format!(
                "Usunąć dokument {} z {}?",
                self.elastic_window.document_id, self.elastic_window.selected_index
            ));
            if ui.button("Potwierdź usunięcie dokumentu").clicked() {
                if let Some((seq, term)) = self.elastic_window.seq {
                    action = Some((
                        reqwest::Method::DELETE,
                        format!(
                            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
                            self.elastic_window.selected_index,
                            encode_segment(&self.elastic_window.document_id)
                        ),
                        String::new(),
                        "action",
                    ));
                }
                self.elastic_window.pending = None;
            }
            if ui.button("Anuluj").clicked() {
                self.elastic_window.pending = None;
            }
        }
        if let Some((method, path, body, mode)) = action {
            self.elastic_window_request(ctx, method, path, body, mode);
        }
    }

    fn elastic_rest_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.label("Żądanie w formacie METODA /ścieżka i opcjonalne JSON w kolejnych wierszach");
        ui.add(
            egui::TextEdit::multiline(&mut self.elastic_window.query)
                .font(egui::TextStyle::Monospace)
                .desired_rows(8)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.elastic_window.query_name)
                    .hint_text("Nazwa zapytania"),
            );
            if ui.button("Zapisz w .kern/elasticsearch").clicked() {
                let name = self.elastic_window.query_name.trim();
                let result = (|| -> Result<(), String> {
                    if name.is_empty()
                        || !name
                            .chars()
                            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
                    {
                        return Err("Nazwa może zawierać litery, cyfry, - i _.".into());
                    }
                    let workspace = self.workspace.as_ref().ok_or("Otwórz projekt")?;
                    let directory = workspace.root().join(".kern/elasticsearch");
                    match fs::symlink_metadata(&directory) {
                        Ok(meta) if meta.is_dir() => {}
                        Ok(_) => return Err("Katalog zapytań musi być zwykłym katalogiem".into()),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            fs::create_dir(&directory).map_err(|e| e.to_string())?
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                    use std::io::Write;
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(directory.join(format!("{name}.es")))
                        .map_err(|e| e.to_string())?;
                    file.write_all(self.elastic_window.query.as_bytes())
                        .map_err(|e| e.to_string())?;
                    Ok(())
                })();
                self.elastic_window.status =
                    result.err().unwrap_or_else(|| "Zapisano zapytanie".into());
            }
        });
        if let Some(workspace) = &self.workspace {
            let directory = workspace.root().join(".kern/elasticsearch");
            if fs::symlink_metadata(&directory).is_ok_and(|meta| meta.is_dir()) {
                if let Ok(entries) = fs::read_dir(directory) {
                    let mut paths: Vec<_> = entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| {
                            path.extension().is_some_and(|ext| ext == "es")
                                && fs::symlink_metadata(path)
                                    .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE)
                        })
                        .collect();
                    paths.sort();
                    egui::CollapsingHeader::new("Zapisane zapytania").show(ui, |ui| {
                        for path in paths {
                            let label = path.file_name().unwrap_or_default().to_string_lossy();
                            if ui.button(label).clicked() {
                                match fs::read_to_string(&path) {
                                    Ok(query) => self.elastic_window.query = query,
                                    Err(error) => {
                                        self.elastic_window.status =
                                            format!("Odczyt zapytania: {error}")
                                    }
                                }
                            }
                        }
                    });
                }
            }
        }
        if ui.button("Wykonaj").clicked() {
            match elasticsearch::parse_query(&self.elastic_window.query) {
                Ok((method, path, body)) => {
                    self.elastic_window_request(ctx, method, path, body, "rest")
                }
                Err(error) => self.elastic_window.status = error,
            }
        }
        egui::ScrollArea::both().show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&self.elastic_window.response).monospace())
                    .selectable(true),
            );
        });
    }
}

fn show_data(ui: &mut Ui, data: &Value) {
    fn tree(ui: &mut Ui, name: &str, value: &Value) {
        match value {
            Value::Object(map) => {
                egui::CollapsingHeader::new(name)
                    .id_salt(ui.next_auto_id())
                    .default_open(true)
                    .show(ui, |ui| {
                        for (key, value) in map {
                            tree(ui, key, value);
                        }
                    });
            }
            Value::Array(values) => {
                egui::CollapsingHeader::new(format!("{name} · {}", values.len()))
                    .id_salt(ui.next_auto_id())
                    .show(ui, |ui| {
                        for (i, value) in values.iter().enumerate() {
                            tree(ui, &i.to_string(), value);
                        }
                    });
            }
            _ => {
                ui.label(format!("{name}  {}", value));
            }
        }
    }
    egui::ScrollArea::both().show(ui, |ui| {
        if data.is_null() {
            ui.label("Wybierz widok lub odśwież dane.");
        } else {
            tree(ui, "Dane", data);
        }
    });
}

fn safe_index(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('_')
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_whitespace() || "/*,?#\\%".contains(c))
}

fn encode_segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_actions_reject_patterns_and_paths() {
        for name in ["", "_all", "*", "a,b", "a/b", "a?x", "..", "a%2fb"] {
            assert!(!safe_index(name), "{name}");
        }
        assert!(safe_index("products-2026.01"));
    }

    #[test]
    fn document_ids_are_single_path_segments() {
        let id = encode_segment("a/b ?#");
        let url = elasticsearch::endpoint("http://localhost:9200", &format!("/products/_doc/{id}"))
            .unwrap();
        assert_eq!(url.path(), "/products/_doc/a%2Fb%20%3F%23");
    }
}
