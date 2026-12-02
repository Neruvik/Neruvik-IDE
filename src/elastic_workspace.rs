use super::{
    chrome, fs, io, json, mpsc, pal, tools, workspace, App, Color32, Context, Frame, Instant,
    Receiver, RichText, Stroke, TryRecvError, Ui, Value, MAX_FILE,
};
use crate::elasticsearch::{self, Auth};
use std::io::Write as _;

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

#[derive(Clone, Copy, PartialEq, Default)]
enum Overview {
    #[default]
    Health,
    Nodes,
    Shards,
}

impl Overview {
    fn request(self) -> (&'static str, &'static str) {
        match self {
            Self::Health => ("/_cluster/health", "overview"),
            Self::Nodes => ("/_cat/nodes?format=json&h=name,ip,heap.percent,ram.percent,cpu,node.role", "nodes"),
            Self::Shards => ("/_cat/shards?format=json&h=index,shard,prirep,state,docs,store,node,unassigned.reason", "shards"),
        }
    }
}

pub struct Panel {
    environment: String,
    page: Page,
    draft: elasticsearch::Config,
    secret: String,
    query: String,
    query_name: String,
    response: String,
    status: String,
    data: Value,
    index_detail: Value,
    index_filter: String,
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
    overview: Overview,
    shard_filter: String,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            environment: String::new(),
            page: Page::Overview,
            draft: elasticsearch::Config::default(),
            secret: String::new(),
            query: "GET /_cluster/health".into(),
            query_name: String::new(),
            response: String::new(),
            status: String::new(),
            data: Value::Null,
            index_detail: Value::Null,
            index_filter: String::new(),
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
            overview: Overview::Health,
            shard_filter: String::new(),
        }
    }
}

impl Panel {
    pub(super) fn is_open(&self) -> bool {
        !self.environment.is_empty()
    }
}

impl App {
    pub(super) fn open_elastic_workspace(&mut self, ctx: &Context) {
        if !self.elastic_workspace.is_open() {
            self.select_elastic_environment(self.environment.clone(), ctx);
        }
        self.show_tool(tools::Tool::Elasticsearch);
    }

    pub(super) fn configure_elastic_environment(&mut self, ctx: &Context) {
        self.select_elastic_environment(self.environment.clone(), ctx);
        self.show_tool(tools::Tool::Elasticsearch);
    }

    fn select_elastic_environment(&mut self, environment: String, ctx: &Context) {
        let config = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.elasticsearch.get(&environment).cloned());
        self.elastic_workspace = Panel {
            environment,
            page: if config.is_some() {
                Page::Overview
            } else {
                Page::Settings
            },
            draft: config.clone().unwrap_or_default(),
            ..Panel::default()
        };
        if config.is_some() {
            self.load_overview(ctx, Overview::Health);
        }
    }

    fn elastic_workspace_request(
        &mut self,
        ctx: &Context,
        method: reqwest::Method,
        path: String,
        body: String,
        mode: &str,
    ) {
        let window = &mut self.elastic_workspace;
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
                let secret = elasticsearch::read_secret(&config, &root, &environment)?;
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

    pub(super) fn poll_elastic_workspace(&mut self) {
        let w = &mut self.elastic_workspace;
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
                            match w.mode.as_str() {
                                "detail" => w.index_detail = value,
                                "action" => {}
                                _ => w.data = value,
                            }
                        }
                        Err(error) => w.status = format!("Nieprawidłowa odpowiedź JSON: {error}"),
                    }
                }
            }
            Err(error) => w.status = error,
        }
    }

    pub(super) fn elastic_workspace_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let environments = workspace.settings.environment_names();
        let mut selected = self.elastic_workspace.environment.clone();
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.spacing_mut().button_padding = egui::vec2(11.0, 5.0);
        ui.spacing_mut().interact_size.y = 28.0;
        let visuals = ui.visuals_mut();
        visuals.extreme_bg_color = pal().terminal;
        visuals.widgets.inactive.weak_bg_fill = pal().card;
        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            widget.corner_radius = 6.0.into();
            widget.expansion = 0.0;
        }

        let header = Frame::new()
            .fill(pal().side)
            .inner_margin(egui::Margin::symmetric(14, 7))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Klaster").color(pal().muted));
                    egui::ComboBox::from_id_salt("elastic-environment")
                        .selected_text(&selected)
                        .show_ui(ui, |ui| {
                            for name in &environments {
                                ui.selectable_value(&mut selected, name.clone(), name);
                            }
                        });
                    if self.elastic_workspace.job.is_some() {
                        ui.spinner();
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&self.elastic_workspace.status).color(pal().muted),
                        )
                        .truncate(),
                    );
                });
            });
        chrome::bottom_border(ui, header.response.rect, pal().line);
        if selected != self.elastic_workspace.environment {
            self.select_elastic_environment(selected, ctx);
        }

        let nav = Frame::new().fill(pal().base).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                for (page, label) in [
                    (Page::Overview, "Przegląd"),
                    (Page::Indices, "Indeksy"),
                    (Page::Documents, "Dokumenty"),
                    (Page::Rest, "REST"),
                    (Page::Settings, "Połączenie"),
                ] {
                    let active = self.elastic_workspace.page == page;
                    if ui
                        .add_enabled_ui(self.elastic_workspace.job.is_none(), |ui| {
                            chrome::tab(ui, None, None, label, active, None)
                        })
                        .inner
                        .clicked()
                        && !active
                    {
                        self.elastic_workspace.pending = None;
                        self.elastic_workspace.page = page;
                        self.elastic_workspace.data = Value::Null;
                        match page {
                            Page::Overview => {
                                self.load_overview(ctx, self.elastic_workspace.overview);
                            }
                            Page::Indices => self.load_elastic_indices(ctx),
                            _ => {}
                        }
                    }
                }
            });
        });
        chrome::bottom_border(ui, nav.response.rect, pal().soft_line);

        egui::ScrollArea::vertical()
            .id_salt(("elastic-content", nav.response.id))
            .show(ui, |ui| {
                Frame::new().inner_margin(14).show(ui, |ui| {
                    if self.elastic_workspace.page != Page::Rest
                        && (self.elastic_workspace.status.starts_with("HTTP 4")
                            || self.elastic_workspace.status.starts_with("HTTP 5"))
                    {
                        egui::CollapsingHeader::new("Szczegóły błędu").show(ui, |ui| {
                            ui.label(&self.elastic_workspace.response);
                        });
                    }
                    match self.elastic_workspace.page {
                        Page::Settings => self.elastic_connection_ui(ui, ctx),
                        Page::Overview => self.elastic_overview_ui(ui, ctx),
                        Page::Indices => self.elastic_indices_ui(ui, ctx),
                        Page::Documents => self.elastic_documents_ui(ui, ctx),
                        Page::Rest => self.elastic_rest_ui(ui, ctx),
                    }
                });
            });
    }

    fn elastic_connection_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let w = &mut self.elastic_workspace;
        ui.heading("Połączenie z klastrem");
        ui.label(RichText::new("Adres klastra").color(pal().muted));
        ui.add(field(&mut w.draft.url, "http://localhost:9200", 350.0));
        ui.label(RichText::new("Uwierzytelnienie").color(pal().muted));
        egui::ComboBox::from_id_salt("elastic-window-auth")
            .selected_text(match w.draft.auth {
                Auth::None => "Bez uwierzytelnienia",
                Auth::Basic => "Login i hasło",
                Auth::ApiKey => "Klucz API",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut w.draft.auth, Auth::None, "Bez uwierzytelnienia");
                ui.selectable_value(&mut w.draft.auth, Auth::Basic, "Login i hasło");
                ui.selectable_value(&mut w.draft.auth, Auth::ApiKey, "Klucz API");
            });
        if w.draft.auth == Auth::Basic {
            ui.add(field(&mut w.draft.username, "Login", 280.0));
        }
        if w.draft.auth != Auth::None {
            ui.add(field(&mut w.secret, "Hasło lub klucz API", 280.0).password(true));
        }
        if primary(ui, "Zapisz połączenie").clicked() {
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
            match result {
                Ok(()) => {
                    self.elastic_workspace.page = Page::Overview;
                    self.elastic_workspace.pending = None;
                    self.load_overview(ctx, Overview::Health);
                }
                Err(error) => w.status = error,
            }
        }
    }

    fn load_overview(&mut self, ctx: &Context, view: Overview) {
        if self.elastic_workspace.overview != view {
            self.elastic_workspace.data = Value::Null;
            self.elastic_workspace.overview = view;
        }
        let (path, mode) = view.request();
        self.elastic_workspace_request(ctx, reqwest::Method::GET, path.into(), String::new(), mode);
    }

    fn elastic_overview_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal_wrapped(|ui| {
            for (view, label) in [
                (Overview::Health, "Stan klastra"),
                (Overview::Nodes, "Węzły"),
                (Overview::Shards, "Shardy"),
            ] {
                let active = self.elastic_workspace.overview == view;
                if ui
                    .add_enabled(
                        self.elastic_workspace.job.is_none(),
                        egui::Button::new(label).selected(active).corner_radius(6.0),
                    )
                    .clicked()
                    && !active
                {
                    self.load_overview(ctx, view);
                }
            }
            if ui.button("Odśwież").clicked() {
                self.load_overview(ctx, self.elastic_workspace.overview);
            }
        });

        let panel = &mut self.elastic_workspace;
        if panel.data.is_null() {
            if panel.job.is_some() {
                ui.label(RichText::new("Pobieranie danych klastra…").color(pal().muted));
            }
            return;
        }
        match panel.overview {
            Overview::Health => cluster_health(ui, &panel.data),
            Overview::Nodes => nodes_table(ui, &panel.data),
            Overview::Shards => shards_view(ui, &panel.data, &mut panel.shard_filter),
        }
        egui::CollapsingHeader::new("Odpowiedź JSON").show(ui, |ui| show_data(ui, &panel.data));
    }

    fn load_elastic_indices(&mut self, ctx: &Context) {
        self.elastic_workspace_request(
            ctx,
            reqwest::Method::GET,
            "/_cat/indices?format=json&h=health,status,index,docs.count,store.size".into(),
            String::new(),
            "indices",
        );
    }

    fn elastic_indices_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Odśwież listę").clicked() {
                self.load_elastic_indices(ctx);
            }
            ui.add(field(
                &mut self.elastic_workspace.index_filter,
                "Filtruj indeksy",
                170.0,
            ));
            ui.add(field(
                &mut self.elastic_workspace.index,
                "Nazwa indeksu",
                170.0,
            ));
            if primary(ui, "Utwórz").clicked() && safe_index(&self.elastic_workspace.index) {
                action = Some((
                    reqwest::Method::PUT,
                    format!("/{}", self.elastic_workspace.index),
                    "{}".into(),
                    "action",
                ));
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, suffix) in [
                ("Mapping", "_mapping"),
                ("Ustawienia", "_settings"),
                ("Aliasy", "_alias"),
                ("Odśwież indeks", "_refresh"),
                ("Otwórz", "_open"),
            ] {
                if ui.button(label).clicked() && safe_index(&self.elastic_workspace.index) {
                    let method = if suffix == "_refresh" || suffix == "_open" {
                        reqwest::Method::POST
                    } else {
                        reqwest::Method::GET
                    };
                    action = Some((
                        method,
                        format!("/{}/{}", self.elastic_workspace.index, suffix),
                        String::new(),
                        "detail",
                    ));
                }
            }
            for (label, operation) in [("Zamknij", "close"), ("Usuń", "delete")] {
                if ui.button(label).clicked() && safe_index(&self.elastic_workspace.index) {
                    self.elastic_workspace.pending_target = self.elastic_workspace.index.clone();
                    self.elastic_workspace.pending = Some(operation.into());
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(field(&mut self.elastic_workspace.alias, "Alias", 170.0));
            for (label, verb) in [("Dodaj alias", "add"), ("Usuń alias", "remove")] {
                if ui.button(label).clicked() && safe_index(&self.elastic_workspace.index) && safe_index(&self.elastic_workspace.alias) {
                    let resource = json!({"index":self.elastic_workspace.index,"alias":self.elastic_workspace.alias});
                    let item = if verb == "add" { json!({"add": resource}) } else { json!({"remove": resource}) };
                    let body = json!({"actions":[item]}).to_string();
                    action = Some((reqwest::Method::POST, "/_aliases".into(), body, "action"));
                }
            }
        });
        if let Some(operation) = self.elastic_workspace.pending.clone() {
            ui.group(|ui| {
                ui.label(format!(
                    "{} indeks {} w klastrze {}?",
                    if operation == "delete" {
                        "Usunąć"
                    } else {
                        "Zamknąć"
                    },
                    self.elastic_workspace.pending_target,
                    self.elastic_workspace.environment
                ));
                if ui.button("Potwierdź").clicked() {
                    let (method, suffix) = if operation == "delete" {
                        (reqwest::Method::DELETE, "")
                    } else {
                        (reqwest::Method::POST, "/_close")
                    };
                    action = Some((
                        method,
                        format!("/{}{suffix}", self.elastic_workspace.pending_target),
                        String::new(),
                        "action",
                    ));
                    self.elastic_workspace.pending = None;
                }
                if ui.button("Anuluj").clicked() {
                    self.elastic_workspace.pending = None;
                }
            });
        }
        if let Some((method, path, body, mode)) = action {
            self.elastic_workspace_request(ctx, method, path, body, mode);
        }
        let panel = &mut self.elastic_workspace;
        if let Some(items) = panel.data.as_array() {
            let mut rows: Vec<_> = items
                .iter()
                .filter(|item| {
                    item["index"]
                        .as_str()
                        .is_some_and(|name| name.contains(&panel.index_filter))
                })
                .collect();
            rows.sort_by(|a, b| a["index"].as_str().cmp(&b["index"].as_str()));
            if rows.is_empty() {
                ui.label("Brak indeksów pasujących do filtra.");
            } else {
                table(
                    ui,
                    "elastic-indices",
                    &["Indeks", "Kondycja", "Stan", "Dokumenty", "Rozmiar"],
                    |ui| {
                        for row in rows {
                            let name = row["index"].as_str().unwrap_or_default();
                            if ui.selectable_label(panel.index == name, name).clicked() {
                                panel.index = name.into();
                                panel.index_detail = Value::Null;
                            }
                            let health = row["health"].as_str().unwrap_or("—");
                            ui.label(RichText::new(health).color(health_color(health)));
                            for key in ["status", "docs.count", "store.size"] {
                                text_cell(ui, row, key);
                            }
                            ui.end_row();
                        }
                    },
                );
            }
        }
        if !panel.index_detail.is_null() {
            egui::CollapsingHeader::new("Szczegóły indeksu")
                .default_open(true)
                .show(ui, |ui| {
                    show_data(ui, &panel.index_detail);
                });
        }
    }

    fn elastic_documents_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut action = None;
        let mut search = false;
        ui.horizontal_wrapped(|ui| {
            ui.add(field(
                &mut self.elastic_workspace.index,
                "Indeks lub alias",
                170.0,
            ));
            ui.checkbox(&mut self.elastic_workspace.search_json, "JSON DSL");
            ui.add(field(
                &mut self.elastic_workspace.filter,
                "Szukaj lub JSON query",
                170.0,
            ));
            if primary(ui, "Szukaj").clicked() {
                self.elastic_workspace.search_page = 0;
                search = true;
            }
            if ui
                .add_enabled(
                    self.elastic_workspace.search_page > 0,
                    egui::Button::new("←"),
                )
                .clicked()
            {
                self.elastic_workspace.search_page -= 1;
                search = true;
            }
            ui.label(format!("Strona {}", self.elastic_workspace.search_page + 1));
            if ui.button("→").clicked() && self.elastic_workspace.search_page < 199 {
                self.elastic_workspace.search_page += 1;
                search = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(field(
                &mut self.elastic_workspace.field_filter,
                "Pole filtra",
                170.0,
            ));
            ui.add(field(
                &mut self.elastic_workspace.field_value,
                "Wartość",
                170.0,
            ));
        });
        if search && safe_index(&self.elastic_workspace.index) {
            let query = if self.elastic_workspace.search_json {
                serde_json::from_str::<Value>(&self.elastic_workspace.filter)
                    .map_err(|e| e.to_string())
            } else if self.elastic_workspace.filter.is_empty() {
                Ok(json!({"match_all": {}}))
            } else {
                Ok(json!({"query_string": {"query": self.elastic_workspace.filter}}))
            };
            match query {
                Ok(mut query) => {
                    let field = self.elastic_workspace.field_filter.trim();
                    if !field.is_empty() {
                        query = json!({"bool": {
                            "must": [query],
                            "filter": [{"match": {(field): self.elastic_workspace.field_value}}],
                        }});
                    }
                    let body = json!({
                        "query": query,
                        "size": 50,
                        "from": self.elastic_workspace.search_page * 50,
                        "seq_no_primary_term": true,
                    });
                    action = Some((
                        reqwest::Method::POST,
                        format!("/{}/_search", self.elastic_workspace.index),
                        body.to_string(),
                        "documents",
                    ));
                }
                Err(error) => self.elastic_workspace.status = format!("Błędny JSON: {error}"),
            }
        }
        let hits = self.elastic_workspace.data["hits"]["hits"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(fields) = hits.first().and_then(|hit| hit["_source"].as_object()) {
            egui::CollapsingHeader::new("Kolumny wyników").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for field in fields.keys() {
                        let mut checked = self.elastic_workspace.columns.contains(field);
                        if ui.checkbox(&mut checked, field).changed() {
                            if checked {
                                self.elastic_workspace.columns.push(field.clone());
                            } else {
                                self.elastic_workspace.columns.retain(|name| name != field);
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
                        .elastic_workspace
                        .columns
                        .iter()
                        .map(|name| format!("{name}: {}", hit["_source"][name]))
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                    if ui
                        .selectable_label(
                            self.elastic_workspace.document_id == id
                                && self.elastic_workspace.selected_index == index,
                            format!("{index} / {id}  {values}"),
                        )
                        .clicked()
                    {
                        self.elastic_workspace.pending = None;
                        self.elastic_workspace.document_id = id.into();
                        self.elastic_workspace.selected_index = index.into();
                        self.elastic_workspace.document =
                            serde_json::to_string_pretty(&hit["_source"]).unwrap_or_default();
                        self.elastic_workspace.seq = hit["_seq_no"]
                            .as_i64()
                            .zip(hit["_primary_term"].as_i64())
                            .filter(|(s, p)| *s >= 0 && *p > 0);
                    }
                }
            });
        ui.separator();
        ui.label("Dokument JSON");
        ui.add(
            egui::TextEdit::multiline(&mut self.elastic_workspace.document)
                .font(egui::TextStyle::Monospace)
                .desired_rows(10)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(field(
                    &mut self.elastic_workspace.document_id,
                    "ID dokumentu",
                    170.0,
                ))
                .changed()
            {
                self.elastic_workspace.seq = None;
                self.elastic_workspace.pending = None;
            }
            if ui.button("Dodaj").clicked()
                && safe_index(&self.elastic_workspace.index)
                && !self.elastic_workspace.document_id.is_empty()
            {
                action = Some((
                    reqwest::Method::PUT,
                    format!(
                        "/{}/_create/{}",
                        self.elastic_workspace.index,
                        encode_segment(&self.elastic_workspace.document_id)
                    ),
                    self.elastic_workspace.document.clone(),
                    "action",
                ));
            }
            if primary(ui, "Zapisz wybrany").clicked() {
                if let Some((seq, term)) = self.elastic_workspace.seq {
                    action = Some((
                        reqwest::Method::PUT,
                        format!(
                            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
                            self.elastic_workspace.selected_index,
                            encode_segment(&self.elastic_workspace.document_id)
                        ),
                        self.elastic_workspace.document.clone(),
                        "action",
                    ));
                } else {
                    self.elastic_workspace.status =
                        "Wybierz dokument z wersją umożliwiającą bezpieczny zapis.".into();
                }
            }
            if ui.button("Usuń wybrany").clicked() && self.elastic_workspace.seq.is_some() {
                self.elastic_workspace.pending = Some("document".into());
            }
        });
        if self.elastic_workspace.pending.as_deref() == Some("document") {
            ui.label(format!(
                "Usunąć dokument {} z {}?",
                self.elastic_workspace.document_id, self.elastic_workspace.selected_index
            ));
            if ui.button("Potwierdź usunięcie dokumentu").clicked() {
                if let Some((seq, term)) = self.elastic_workspace.seq {
                    action = Some((
                        reqwest::Method::DELETE,
                        format!(
                            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
                            self.elastic_workspace.selected_index,
                            encode_segment(&self.elastic_workspace.document_id)
                        ),
                        String::new(),
                        "action",
                    ));
                }
                self.elastic_workspace.pending = None;
            }
            if ui.button("Anuluj").clicked() {
                self.elastic_workspace.pending = None;
            }
        }
        if let Some((method, path, body, mode)) = action {
            self.elastic_workspace_request(ctx, method, path, body, mode);
        }
    }

    fn elastic_rest_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.label("Żądanie w formacie METODA /ścieżka i opcjonalne JSON w kolejnych wierszach");
        ui.add(
            egui::TextEdit::multiline(&mut self.elastic_workspace.query)
                .font(egui::TextStyle::Monospace)
                .desired_rows(8)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            ui.add(field(
                &mut self.elastic_workspace.query_name,
                "Nazwa zapytania",
                170.0,
            ));
            if ui.button("Zapisz w .kern/elasticsearch").clicked() {
                let name = self.elastic_workspace.query_name.trim();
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
                            fs::create_dir(&directory).map_err(|e| e.to_string())?;
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(directory.join(format!("{name}.es")))
                        .map_err(|e| e.to_string())?;
                    file.write_all(self.elastic_workspace.query.as_bytes())
                        .map_err(|e| e.to_string())?;
                    Ok(())
                })();
                self.elastic_workspace.status =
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
                                    Ok(query) => self.elastic_workspace.query = query,
                                    Err(error) => {
                                        self.elastic_workspace.status =
                                            format!("Odczyt zapytania: {error}");
                                    }
                                }
                            }
                        }
                    });
                }
            }
        }
        if primary(ui, "Wykonaj").clicked() {
            match elasticsearch::parse_query(&self.elastic_workspace.query) {
                Ok((method, path, body)) => {
                    self.elastic_workspace_request(ctx, method, path, body, "rest");
                }
                Err(error) => self.elastic_workspace.status = error,
            }
        }
        egui::ScrollArea::both().show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&self.elastic_workspace.response).monospace())
                    .selectable(true),
            );
        });
    }
}

fn field<'a>(text: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(pal().muted))
        .desired_width(width)
        .margin(egui::Margin::symmetric(10, 6))
}

fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(pal().ink))
            .corner_radius(6.0)
            .fill(pal().active)
            .stroke(Stroke::new(1.0_f32, pal().accent)),
    )
}

fn metric(ui: &mut Ui, title: &str, value: &str, color: Color32) {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_width(105.0);
            ui.label(RichText::new(title).color(pal().muted).size(12.0));
            ui.label(RichText::new(value).color(color).size(21.0).strong());
        });
}

fn health_color(status: &str) -> Color32 {
    match status {
        "green" => pal().green,
        "yellow" => pal().amber,
        "red" => pal().error,
        _ => pal().muted,
    }
}

fn cluster_health(ui: &mut Ui, data: &Value) {
    let palette = pal();
    ui.heading(data["cluster_name"].as_str().unwrap_or("Klaster"));
    ui.horizontal_wrapped(|ui| {
        let status = data["status"].as_str().unwrap_or("—");
        metric(
            ui,
            "Stan klastra",
            &status.to_uppercase(),
            health_color(status),
        );
        for (label, key) in [
            ("Węzły", "number_of_nodes"),
            ("Aktywne shardy", "active_shards"),
            ("Nieprzydzielone", "unassigned_shards"),
        ] {
            let count = data[key]
                .as_u64()
                .map_or_else(|| "—".into(), |n| n.to_string());
            metric(ui, label, &count, palette.ink);
        }
    });
    if let Some(percent) = data["active_shards_percent_as_number"].as_f64() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a fraction between 0 and 1"
        )]
        let fraction = (percent / 100.0) as f32;
        ui.add(
            egui::ProgressBar::new(fraction)
                .fill(palette.green)
                .desired_height(19.0)
                .text(format!("{percent:.0}% aktywnych shardów")),
        );
    }
}

fn table(ui: &mut Ui, id: &str, headers: &[&str], rows: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(6)
        .inner_margin(10)
        .show(ui, |ui| {
            egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                egui::Grid::new(id)
                    .striped(true)
                    .spacing([16.0, 7.0])
                    .show(ui, |ui| {
                        for header in headers {
                            ui.label(RichText::new(*header).strong().color(pal().muted));
                        }
                        ui.end_row();
                        rows(ui);
                    });
            });
        });
}

fn text_cell(ui: &mut Ui, row: &Value, key: &str) {
    ui.label(
        row[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .unwrap_or("—"),
    );
}

fn usage_bar(ui: &mut Ui, value: &Value) {
    let percent = value
        .as_str()
        .and_then(|value| value.parse::<u8>().ok())
        .filter(|value| *value <= 100);
    if let Some(percent) = percent {
        let palette = pal();
        let color = match percent {
            90.. => palette.error,
            75.. => palette.amber,
            _ => palette.accent,
        };
        ui.add(
            egui::ProgressBar::new(f32::from(percent) / 100.0)
                .desired_width(85.0)
                .desired_height(17.0)
                .fill(color)
                .text(format!("{percent}%")),
        );
    } else {
        ui.label("—");
    }
}

fn nodes_table(ui: &mut Ui, data: &Value) {
    let Some(nodes) = data.as_array() else {
        return;
    };
    if nodes.is_empty() {
        ui.label("Brak węzłów.");
        return;
    }
    ui.heading(format!("Węzły · {}", nodes.len()));
    table(
        ui,
        "elastic-nodes",
        &["Węzeł", "Adres IP", "Role", "CPU", "RAM", "JVM"],
        |ui| {
            for node in nodes {
                for key in ["name", "ip", "node.role"] {
                    text_cell(ui, node, key);
                }
                for key in ["cpu", "ram.percent", "heap.percent"] {
                    usage_bar(ui, &node[key]);
                }
                ui.end_row();
            }
        },
    );
}

const SHARD_STATES: [&str; 4] = ["STARTED", "INITIALIZING", "RELOCATING", "UNASSIGNED"];

fn shard_state_index(row: &Value) -> usize {
    SHARD_STATES
        .iter()
        .position(|state| row["state"].as_str() == Some(state))
        .unwrap_or(SHARD_STATES.len())
}

fn shard_state_colors() -> [Color32; 5] {
    [
        pal().green,
        pal().amber,
        pal().blue,
        pal().error,
        pal().muted,
    ]
}

fn shards_view(ui: &mut Ui, data: &Value, filter: &mut String) {
    let Some(shards) = data.as_array() else {
        return;
    };
    ui.heading(format!("Shardy · {}", shards.len()));
    if shards.is_empty() {
        ui.label("Brak shardów.");
        return;
    }

    let colors = shard_state_colors();
    let mut counts = [0; 5];
    for shard in shards {
        counts[shard_state_index(shard)] += 1;
    }
    let (bar, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    let mut x = bar.left();
    for (count, color) in counts.into_iter().zip(colors) {
        let end = x + bar.width() * (count as f32 / shards.len() as f32);
        if count > 0 {
            ui.painter().rect_filled(
                egui::Rect::from_min_max(egui::pos2(x, bar.top()), egui::pos2(end, bar.bottom())),
                0.0,
                color,
            );
        }
        x = end;
    }
    ui.horizontal_wrapped(|ui| {
        for (i, label) in [
            "Aktywne",
            "Inicjalizacja",
            "Relokacja",
            "Nieprzydzielone",
            "Inne",
        ]
        .into_iter()
        .enumerate()
        {
            if i < SHARD_STATES.len() || counts[i] > 0 {
                ui.label(
                    RichText::new(format!("{label}  {}", counts[i]))
                        .color(colors[i])
                        .strong(),
                );
            }
        }
    });
    ui.add(field(
        filter,
        "Filtruj po indeksie, węźle lub stanie",
        280.0,
    ));
    let query = filter.trim().to_lowercase();
    let mut matching = shards
        .iter()
        .filter(|row| {
            query.is_empty()
                || ["index", "node", "state"].into_iter().any(|key| {
                    row[key]
                        .as_str()
                        .is_some_and(|text| text.to_lowercase().contains(&query))
                })
        })
        .peekable();
    if matching.peek().is_none() {
        ui.label("Brak shardów pasujących do filtra.");
        return;
    }
    table(
        ui,
        "elastic-shards",
        &[
            "Indeks",
            "Shard",
            "Typ",
            "Stan",
            "Węzeł",
            "Dokumenty",
            "Rozmiar",
            "Powód",
        ],
        |ui| {
            for row in matching {
                let name = row["index"].as_str().unwrap_or("—");
                ui.add_sized([180.0, 20.0], egui::Label::new(name).truncate())
                    .on_hover_text(name);
                text_cell(ui, row, "shard");
                ui.label(match row["prirep"].as_str() {
                    Some("p") => "Główny",
                    Some("r") => "Replika",
                    _ => "—",
                });
                ui.label(
                    RichText::new(row["state"].as_str().unwrap_or("—"))
                        .color(colors[shard_state_index(row)]),
                );
                for key in ["node", "docs", "store", "unassigned.reason"] {
                    text_cell(ui, row, key);
                }
                ui.end_row();
            }
        },
    );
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
                ui.label(format!("{name}  {value}"));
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
    use std::path::Path;

    #[test]
    fn elastic_workspace_uses_the_editor_tab_and_keeps_the_file_open() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::write(project.path().join("query.es"), "GET /_cluster/health")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.preferences_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(Path::new("query.es"));
        let active_file = app.active;

        app.open_elastic_workspace(&ctx);
        app.open_elastic_workspace(&ctx);
        assert_eq!(app.tools, [tools::Tool::Elasticsearch]);
        assert_eq!(app.tool, Some(tools::Tool::Elasticsearch));
        let output = ctx.run(egui::RawInput::default(), |ctx| app.workbench(ctx));
        assert_eq!(output.viewport_output.len(), 1);
        assert_eq!(app.active, active_file);

        app.open_tab(Path::new("query.es"));
        assert_eq!(app.tool, None);
        assert!(app.tools.contains(&tools::Tool::Elasticsearch));
        app.close_tool(tools::Tool::Elasticsearch);
        assert_eq!(app.tools, [] as [tools::Tool; 0]);
        assert_eq!(app.active, active_file);
        Ok(())
    }

    #[test]
    fn shard_summary_counts_states_and_filter_limits_rows() {
        let ctx = Context::default();
        let data = json!([
            {"index": "catalogue", "state": "STARTED", "prirep": "p", "node": "blue"},
            {"index": "orders", "state": "UNASSIGNED", "prirep": "r", "unassigned.reason": "NODE_LEFT"},
            {"index": "archive", "state": "UNKNOWN"},
        ]);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                shards_view(ui, &data, &mut "orders".into());
            });
        });
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        for expected in [
            "Aktywne  1",
            "Nieprzydzielone  1",
            "Inne  1",
            "orders",
            "NODE_LEFT",
        ] {
            assert!(text.contains(&expected), "{text:?}");
        }
        assert!(!text.contains(&"catalogue"));
        assert!(!text.contains(&"archive"));
    }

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
