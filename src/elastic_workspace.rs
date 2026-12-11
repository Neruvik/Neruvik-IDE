mod dashboard;
mod document;
mod rest;

use super::{
    chrome, json, mpsc, pal, tools, workspace, App, Color32, Context, Frame, Instant, Receiver,
    RichText, Stroke, TryRecvError, Ui, Value, Workspace,
};
use crate::elasticsearch::{self, Auth};

use std::borrow::Cow;

type RequestResult = Result<(u16, String, u128), String>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
enum Page {
    #[default]
    Overview,
    Indices,
    Documents,
    Rest,
    Diagnostics,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Overview {
    #[default]
    Health,
    Shards,
}

pub struct Panel {
    environment: String,
    page: Page,
    draft: elasticsearch::Config,
    secret: String,
    rest: rest::Console,
    diagnostic: Option<Diagnostic>,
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
    requested_search_page: usize,
    search_source: SearchSource,
    columns: Vec<String>,
    document_preview: Option<document::Preview>,
    document: String,
    document_id: String,
    selected_index: String,
    seq: Option<(i64, i64)>,
    selected_source_complete: bool,
    pending: Option<String>,
    pending_target: String,
    job: Option<Receiver<RequestResult>>,
    mode: String,
    overview: Overview,
    dashboard: dashboard::Dashboard,
    reload_indices: bool,
    shard_filter: String,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            environment: String::new(),
            page: Page::Overview,
            draft: elasticsearch::Config::default(),
            secret: String::new(),
            rest: rest::Console::default(),
            diagnostic: None,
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
            requested_search_page: 0,
            search_source: SearchSource::Full,
            columns: Vec::new(),
            document_preview: None,
            document: "{}".into(),
            document_id: String::new(),
            selected_index: String::new(),
            seq: None,
            selected_source_complete: false,
            pending: None,
            pending_target: String::new(),
            job: None,
            mode: String::new(),
            overview: Overview::Health,
            dashboard: dashboard::Dashboard::default(),
            reload_indices: false,
            shard_filter: String::new(),
        }
    }
}

impl Panel {
    pub(super) fn is_open(&self) -> bool {
        !self.environment.is_empty()
    }

    fn connection_form(&mut self, ui: &mut Ui) -> bool {
        section_title(ui, &t!("es.connection.title"));
        ui.label(RichText::new(t!("es.connection.address")).color(pal().muted));
        ui.add(field(&mut self.draft.url, "http://localhost:9200", 350.0));
        ui.label(RichText::new(t!("es.connection.auth")).color(pal().muted));
        egui::ComboBox::from_id_salt("elastic-window-auth")
            .selected_text(auth_label(self.draft.auth))
            .show_ui(ui, |ui| {
                for auth in [Auth::None, Auth::Basic, Auth::ApiKey] {
                    ui.selectable_value(&mut self.draft.auth, auth, auth_label(auth));
                }
            });
        if self.draft.auth == Auth::Basic {
            ui.add(field(
                &mut self.draft.username,
                &t!("es.connection.username"),
                280.0,
            ));
        }
        if self.draft.auth != Auth::None {
            ui.add(field(&mut self.secret, &t!("es.connection.secret"), 280.0).password(true));
        }
        primary(ui, &t!("es.connection.save")).clicked()
    }

    fn header(&self, ui: &mut Ui, environments: &[String]) -> Option<String> {
        let mut selected = self.environment.clone();
        ui.horizontal_wrapped(|ui| {
            let title = match self.page {
                Page::Overview => Cow::Borrowed(self.dashboard.name()),
                Page::Indices => t!("es.page.indices"),
                Page::Documents => t!("es.page.documents"),
                Page::Rest => t!("es.page.rest"),
                Page::Diagnostics => t!("es.page.diagnostics"),
                Page::Settings => t!("es.page.settings"),
            };
            ui.label(RichText::new(title).strong().size(27.0));
            if let Some(version) = &self.dashboard.version {
                ui.label(RichText::new(format!("Elasticsearch {version}")).color(pal().muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(self.job.is_none(), |ui| {
                    egui::ComboBox::from_id_salt("elastic-environment")
                        .width(125.0)
                        .selected_text(&selected)
                        .show_ui(ui, |ui| {
                            for name in environments {
                                ui.selectable_value(&mut selected, name.clone(), name);
                            }
                        });
                });
                ui.label(RichText::new(t!("es.environment")).color(pal().muted));
            });
        });
        (selected != self.environment).then_some(selected)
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
            self.start_elastic_dashboard(ctx);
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
            let status = t!("es.configure_connection").into_owned();
            if mode == "rest" {
                window.rest.status = status;
            } else {
                window.status = status;
            }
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
        if mode != "rest" {
            window.status = t!("es.connecting").into_owned();
        }
    }

    pub(super) fn poll_elastic_workspace(&mut self) {
        let w = &mut self.elastic_workspace;
        w.dashboard.poll();
        let Some(result) = w.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err(t!("es.job_lost").into_owned())),
            Err(TryRecvError::Empty) => None,
        }) else {
            return;
        };
        w.job = None;
        match result {
            Ok((code, body, elapsed)) => {
                let status = format!("HTTP {code} · {elapsed} ms");
                if w.mode == "rest" {
                    w.rest.status = status;
                    w.rest.response = body;
                    return;
                }
                w.status = status;
                w.response = body.clone();
                if (200..300).contains(&code) {
                    match serde_json::from_str::<Value>(&body) {
                        Ok(value) => {
                            if matches!(w.mode.as_str(), "documents" | "documents-filtered") {
                                w.search_page = w.requested_search_page;
                                w.search_source = if w.mode == "documents" {
                                    SearchSource::Full
                                } else {
                                    SearchSource::Filtered
                                };
                                if w.columns.is_empty() {
                                    if let Some(fields) =
                                        value["hits"]["hits"][0]["_source"].as_object()
                                    {
                                        w.columns = fields.keys().take(4).cloned().collect();
                                    }
                                }
                            }
                            match w.mode.as_str() {
                                "detail" => w.index_detail = value,
                                "index-action" => {
                                    w.index_detail = Value::Null;
                                    w.reload_indices = true;
                                }
                                "action" => {}
                                _ => w.data = value,
                            }
                        }
                        Err(error) => {
                            w.status = t!("es_dashboard.invalid_json", error = error).into_owned();
                        }
                    }
                }
            }
            Err(error) => {
                if w.mode == "rest" {
                    w.rest.response.clear();
                    w.rest.status = error;
                } else {
                    w.status = error;
                }
            }
        }
    }

    pub(super) fn elastic_workspace_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let environments = workspace.settings.environment_names();
        ui.spacing_mut().item_spacing.y = 9.0;
        if let Some(page) = self.elastic_navigation(ui) {
            self.select_elastic_page(page, ctx);
        }

        let environment = Frame::new()
            .inner_margin(egui::Margin::symmetric(20, 7))
            .show(ui, |ui| self.elastic_workspace.header(ui, &environments))
            .inner;
        if let Some(environment) = environment {
            self.select_elastic_environment(environment, ctx);
        }

        egui::ScrollArea::vertical()
            .id_salt((
                "elastic-content",
                self.elastic_workspace.page,
                self.elastic_workspace.document_preview.is_some(),
            ))
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(egui::Margin::symmetric(20, 8))
                    .show(ui, |ui| {
                        let panel = &mut self.elastic_workspace;
                        if panel.page != Page::Rest && !panel.status.is_empty() {
                            ui.label(RichText::new(&panel.status).color(pal().muted));
                            if panel.status.starts_with("HTTP 4")
                                || panel.status.starts_with("HTTP 5")
                            {
                                egui::CollapsingHeader::new(t!("es.error_details"))
                                    .id_salt("es_error_details")
                                    .show(ui, |ui| {
                                        ui.add(egui::Label::new(&panel.response).selectable(true));
                                    });
                            }
                        }
                        match panel.page {
                            Page::Settings => self.elastic_connection_ui(ui, ctx),
                            Page::Overview => self.elastic_overview_ui(ui, ctx),
                            Page::Indices => self.elastic_indices_ui(ui, ctx),
                            Page::Documents => self.elastic_documents_ui(ui, ctx),
                            Page::Rest => self.elastic_rest_ui(ui, ctx),
                            Page::Diagnostics => self.elastic_diagnostics_ui(ui, ctx),
                        }
                    });
            });
    }

    fn elastic_navigation(&self, ui: &mut Ui) -> Option<Page> {
        let panel = &self.elastic_workspace;
        let nav = Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let mut picked = None;
                    for (page, label) in [
                        (Page::Overview, t!("es.nav.overview")),
                        (Page::Indices, t!("es.page.indices")),
                        (Page::Documents, t!("es.page.documents")),
                        (Page::Rest, Cow::Borrowed("REST")),
                        (Page::Diagnostics, t!("es.nav.diagnostics")),
                        (Page::Settings, t!("es.nav.connection")),
                    ] {
                        let active = panel.page == page;
                        if ui
                            .add_enabled_ui(panel.job.is_none(), |ui| {
                                chrome::tab(ui, None, None, &label, active, None)
                            })
                            .inner
                            .clicked()
                            && !active
                        {
                            picked = Some(page);
                        }
                    }
                    picked
                })
                .inner
            });
        chrome::bottom_border(ui, nav.response.rect, pal().line);
        nav.inner
    }

    fn select_elastic_page(&mut self, page: Page, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        panel.page = page;
        panel.pending = None;
        panel.document_preview = None;
        panel.data = Value::Null;
        panel.status.clear();
        if page == Page::Documents {
            panel.search_page = 0;
        }
        match page {
            Page::Overview => self.load_overview(ctx, self.elastic_workspace.overview),
            Page::Indices => self.load_elastic_indices(ctx),
            _ => {}
        }
    }

    fn elastic_connection_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let w = &mut self.elastic_workspace;
        let save = card(ui, |ui| w.connection_form(ui));
        if save {
            let result = (|| -> Result<(), String> {
                elasticsearch::endpoint(&w.draft.url, "/")?;
                if w.draft.auth == Auth::Basic && w.draft.username.trim().is_empty() {
                    return Err(t!("es.error.username").into_owned());
                }
                let workspace = self
                    .workspace
                    .as_mut()
                    .ok_or_else(|| t!("es.error.open_project").into_owned())?;
                if w.draft.auth != Auth::None && !w.secret.is_empty() {
                    elasticsearch::save_secret(
                        workspace.root(),
                        &w.environment,
                        &w.draft.url,
                        &w.secret,
                    )?;
                    w.secret.clear();
                }
                let mut settings = workspace.settings.clone();
                settings
                    .elasticsearch
                    .insert(w.environment.clone(), w.draft.clone());
                workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings)
                    .map_err(|e| e.to_string())?;
                workspace.settings = settings;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.elastic_workspace.page = Page::Overview;
                    self.elastic_workspace.pending = None;
                    self.elastic_workspace.dashboard = dashboard::Dashboard::default();
                    self.elastic_workspace.status.clear();
                    self.load_overview(ctx, Overview::Health);
                }
                Err(error) => w.status = error,
            }
        }
    }

    fn start_elastic_dashboard(&mut self, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        if let Some(workspace) = &self.workspace {
            if let Some(config) = workspace.settings.elasticsearch.get(&panel.environment) {
                panel.dashboard.start(
                    ctx,
                    config.clone(),
                    workspace.root().to_path_buf(),
                    panel.environment.clone(),
                );
            }
        }
    }

    fn load_overview(&mut self, ctx: &Context, view: Overview) {
        let panel = &mut self.elastic_workspace;
        if panel.overview != view {
            panel.data = Value::Null;
            panel.status.clear();
            panel.overview = view;
        }
        match view {
            Overview::Health => {
                if panel.dashboard.ready() {
                    self.start_elastic_dashboard(ctx);
                }
            }
            Overview::Shards => self.elastic_workspace_request(
                ctx,
                reqwest::Method::GET,
                "/_cat/shards?format=json&h=index,shard,prirep,state,docs,store,node,unassigned.reason".into(),
                String::new(),
                "shards",
            ),
        }
    }

    fn elastic_overview_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        if panel.overview == Overview::Health {
            if panel.draft.url.is_empty() {
                ui.label(t!("es.configure_address"));
                return;
            }
            let action = panel.dashboard.show(ui);
            let refresh = action.refresh || panel.dashboard.ready();
            panel.dashboard.repaint_after(ctx);
            if action.shards {
                self.load_overview(ctx, Overview::Shards);
            } else if refresh {
                self.start_elastic_dashboard(ctx);
            }
            return;
        }

        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    panel.job.is_none(),
                    egui::Button::new(t!("es.cluster_overview")),
                )
                .clicked()
            {
                action = Some(Overview::Health);
            }
            if ui
                .add_enabled(
                    panel.job.is_none(),
                    egui::Button::new(t!("es_dashboard.refresh")),
                )
                .clicked()
            {
                action = Some(Overview::Shards);
            }
        });
        shards_view(ui, &panel.data, &mut panel.shard_filter);
        if !panel.data.is_null() {
            egui::CollapsingHeader::new(t!("es.json_response"))
                .id_salt("es_json_response")
                .show(ui, |ui| show_data(ui, &panel.data));
        }
        if let Some(view) = action {
            self.load_overview(ctx, view);
        }
    }

    fn load_elastic_indices(&mut self, ctx: &Context) {
        self.elastic_workspace_request(
            ctx,
            reqwest::Method::GET,
            "/_cat/indices?format=json&h=health,status,index,pri,rep,docs.count,store.size".into(),
            String::new(),
            "indices",
        );
    }

    fn elastic_indices_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let mut open_documents = false;
        let mut refresh = false;
        let action = ui
            .add_enabled_ui(panel.job.is_none(), |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(field(
                            &mut panel.index_filter,
                            &t!("es.indices.filter"),
                            220.0,
                        ));
                        refresh = ui.button(t!("es.indices.refresh")).clicked();
                    });
                });
                panel.index_table(ui);

                card(ui, |ui| {
                    section_title(ui, &t!("es.indices.operations"));
                    let mut action = ui
                        .horizontal_wrapped(|ui| {
                            let action = panel.index_fields(ui);
                            open_documents = ui
                                .add_enabled(
                                    safe_index(&panel.index),
                                    egui::Button::new(t!("es.indices.show_documents")),
                                )
                                .clicked();
                            action
                        })
                        .inner;
                    for call in [
                        panel.index_buttons(ui),
                        panel.alias_row(ui),
                        panel.index_confirmation(ui),
                    ] {
                        action = call.or(action);
                    }
                    if !panel.index_detail.is_null() {
                        egui::CollapsingHeader::new(t!("es.indices.response"))
                            .id_salt("es_index_response")
                            .default_open(true)
                            .show(ui, |ui| show_data(ui, &panel.index_detail));
                    }
                    action
                })
            })
            .inner;
        if let Some((method, path, body, mode)) = action {
            self.elastic_workspace_request(ctx, method, path, body, mode);
        } else if open_documents {
            self.select_elastic_page(Page::Documents, ctx);
            self.run_elastic_search(ctx, 0);
        } else if refresh || (panel.job.is_none() && std::mem::take(&mut panel.reload_indices)) {
            self.load_elastic_indices(ctx);
        }
    }

    fn elastic_documents_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.elastic_workspace.document_preview.is_some() {
            self.elastic_document_preview_ui(ui);
            return;
        }
        let panel = &mut self.elastic_workspace;
        let hits_data = std::mem::take(&mut panel.data);
        let hits = hits_data["hits"]["hits"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let busy = panel.job.is_some();
        let search = ui
            .add_enabled_ui(!busy, |ui| card(ui, |ui| panel.search_bar(ui, hits)))
            .inner;
        let action = ui
            .add_enabled_ui(!busy, |ui| {
                if ui.available_width() >= 710.0 {
                    ui.columns(2, |columns| {
                        panel.search_results(&mut columns[0], &hits_data, hits);
                        panel.edit_document(&mut columns[1])
                    })
                } else {
                    panel.search_results(ui, &hits_data, hits);
                    panel.edit_document(ui)
                }
            })
            .inner;
        panel.data = hits_data;
        if let Some((method, path, body, mode)) = action {
            self.elastic_workspace_request(ctx, method, path, body, mode);
        } else if let Some(search) = search {
            match search {
                SearchAction::Run(page) => self.run_elastic_search(ctx, page),
                SearchAction::OpenRest => match panel.search_call(panel.search_page) {
                    Ok((method, path, body, _)) => {
                        let body = serde_json::from_str::<Value>(&body)
                            .ok()
                            .and_then(|value| serde_json::to_string_pretty(&value).ok())
                            .unwrap_or(body);
                        panel.rest.query = format!("{method} {path}\n{body}");
                        self.select_elastic_page(Page::Rest, ctx);
                    }
                    Err(error) => panel.status = error,
                },
            }
        }
    }

    fn run_elastic_search(&mut self, ctx: &Context, page: usize) {
        let panel = &mut self.elastic_workspace;
        match panel.search_call(page) {
            Ok((method, path, body, mode)) => {
                panel.requested_search_page = page;
                self.elastic_workspace_request(ctx, method, path, body, mode);
            }
            Err(error) => panel.status = error,
        }
    }

    fn elastic_diagnostics_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let call = card(ui, |ui| {
            ui.label(t!("es.diagnostics.hint"));
            ui.horizontal_wrapped(|ui| {
                let mut selected = None;
                for diagnostic in Diagnostic::ALL {
                    if ui
                        .add_enabled(
                            panel.job.is_none(),
                            crate::theme::toggle(
                                RichText::new(diagnostic.title().into_owned()),
                                panel.diagnostic == Some(diagnostic),
                                6,
                            ),
                        )
                        .clicked()
                    {
                        selected = Some(diagnostic);
                    }
                }
                selected
            })
            .inner
        });
        if let Some(diagnostic) = call {
            panel.diagnostic = Some(diagnostic);
            panel.data = Value::Null;
            self.elastic_workspace_request(
                ctx,
                reqwest::Method::GET,
                diagnostic.path().into(),
                String::new(),
                "diagnostics",
            );
        } else if let Some(diagnostic) = panel.diagnostic.filter(|_| !panel.data.is_null()) {
            card(ui, |ui| {
                section_title(ui, &diagnostic.title());
                show_data(ui, &panel.data);
            });
        }
    }

    fn elastic_rest_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let root = self.workspace.as_ref().map(Workspace::root);
        let Some(query) = panel.rest.show(ui, root, panel.job.is_some()) else {
            return;
        };
        match elasticsearch::parse_query(&query) {
            Ok((method, path, body)) => {
                panel.rest.record(query);
                self.elastic_workspace_request(ctx, method, path, body, "rest");
            }
            Err(error) => panel.rest.status = error,
        }
    }
}

fn field<'a>(text: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    crate::theme::input(text)
        .hint_text(hint)
        .desired_width(width)
}

fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(crate::theme::primary(egui::Button::new(label)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchSource {
    Full,
    Filtered,
}

enum SearchAction {
    Run(usize),
    OpenRest,
}

#[derive(Clone, Copy, PartialEq)]
enum Diagnostic {
    Pending,
    Running,
    Recovery,
    Allocation,
}

impl Diagnostic {
    const ALL: [Self; 4] = [
        Self::Pending,
        Self::Running,
        Self::Recovery,
        Self::Allocation,
    ];

    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Pending => t!("es.diagnostics.pending"),
            Self::Running => t!("es.diagnostics.tasks"),
            Self::Recovery => t!("es.diagnostics.recovery"),
            Self::Allocation => t!("es.diagnostics.allocation"),
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Pending => "/_cluster/pending_tasks",
            Self::Running => "/_tasks?detailed=true",
            Self::Recovery => "/_recovery?active_only=true",
            Self::Allocation => "/_cluster/allocation/explain",
        }
    }
}

fn auth_label(auth: Auth) -> Cow<'static, str> {
    match auth {
        Auth::None => t!("es.connection.auth_none"),
        Auth::Basic => t!("es.connection.auth_basic"),
        Auth::ApiKey => t!("es.connection.auth_api_key"),
    }
}

fn section_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).strong().size(19.0));
}

fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(6)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        })
        .inner
}

fn metric(ui: &mut Ui, title: &str, value: &str, color: Color32) {
    card(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(title).color(pal().muted).size(12.0)).truncate());
        ui.label(RichText::new(value).color(color).size(27.0).strong());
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

fn table(ui: &mut Ui, id: &str, headers: &[impl AsRef<str>], rows: impl FnOnce(&mut Ui)) {
    card(ui, |ui| {
        let minimum = (ui.available_width() / headers.len() as f32 - 16.0).clamp(35.0, 170.0);
        egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
            egui::Grid::new(id)
                .striped(true)
                .num_columns(headers.len())
                .min_col_width(minimum)
                .spacing([16.0, 7.0])
                .show(ui, |ui| {
                    for header in headers {
                        ui.label(RichText::new(header.as_ref()).strong().color(pal().muted));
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

fn usage_bar(ui: &mut Ui, percent: Option<u8>) {
    let Some(percent) = percent else {
        ui.label("—");
        return;
    };
    let color = match percent {
        90.. => pal().error,
        75.. => pal().amber,
        _ => pal().green,
    };
    ui.horizontal(|ui| {
        ui.add_sized([33.0, 20.0], egui::Label::new(format!("{percent}%")));
        ui.add(
            egui::ProgressBar::new(f32::from(percent) / 100.0)
                .desired_width(66.0)
                .desired_height(7.0)
                .fill(color),
        );
    });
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
    ui.heading(t!("es.shards.title", count = shards.len()));
    if shards.is_empty() {
        ui.label(t!("es.shards.none"));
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
            t!("es.shards.active"),
            t!("es.shards.initializing"),
            t!("es.shards.relocating"),
            t!("es.shards.unassigned"),
            t!("es.shards.other"),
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
    ui.add(field(filter, &t!("es.shards.filter"), 280.0));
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
        ui.label(t!("es.shards.no_match"));
        return;
    }
    table(
        ui,
        "elastic-shards",
        &[
            t!("es.shards.col_index"),
            t!("es.shards.col_shard"),
            t!("es.shards.col_type"),
            t!("es.shards.col_state"),
            t!("es.shards.col_node"),
            t!("es.shards.col_documents"),
            t!("es.shards.col_size"),
            t!("es.shards.col_reason"),
        ],
        |ui| {
            for row in matching {
                let name = row["index"].as_str().unwrap_or("—");
                ui.add_sized([180.0, 20.0], egui::Label::new(name).truncate())
                    .on_hover_text(name);
                text_cell(ui, row, "shard");
                ui.label(match row["prirep"].as_str() {
                    Some("p") => t!("es.shards.primary"),
                    Some("r") => t!("es.shards.replica"),
                    _ => "—".into(),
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
            ui.label(t!("es.select_view"));
        } else {
            tree(ui, &t!("es.data"), data);
        }
    });
}

fn table_value(ui: &mut Ui, value: &str) {
    ui.add_sized([128.0, 20.0], egui::Label::new(value).truncate())
        .on_hover_text(value);
}

fn valid_search_target(target: &str) -> bool {
    target.split(',').all(|part| {
        if part == "*" {
            return true;
        }
        !part.is_empty() && !part.starts_with(['-', '+']) && safe_index(&part.replace('*', "x"))
    })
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

/// A request to the cluster: method, path, body, and what to do with the response.
type Call = (reqwest::Method, String, String, &'static str);

impl Panel {
    /// Index name and creation action.
    fn index_fields(&mut self, ui: &mut Ui) -> Option<Call> {
        if ui
            .add(field(&mut self.index, &t!("es.indices.name"), 200.0))
            .changed()
        {
            self.index_detail = Value::Null;
            self.pending = None;
        }
        ui.add_enabled_ui(safe_index(&self.index), |ui| {
            primary(ui, &t!("es.indices.create"))
        })
        .inner
        .clicked()
        .then(|| {
            (
                reqwest::Method::PUT,
                format!("/{}", self.index),
                "{}".into(),
                "index-action",
            )
        })
    }

    /// Details of the named index, and Close and Delete, which ask first.
    fn index_buttons(&mut self, ui: &mut Ui) -> Option<Call> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            for (label, suffix) in [
                (t!("es.indices.mapping"), "_mapping"),
                (t!("es.indices.settings"), "_settings"),
                (t!("es_rest.example.aliases"), "_alias"),
                (t!("es.indices.refresh_index"), "_refresh"),
                (t!("common.open"), "_open"),
            ] {
                if ui
                    .add_enabled(safe_index(&self.index), egui::Button::new(label))
                    .clicked()
                {
                    let method = if suffix == "_refresh" || suffix == "_open" {
                        reqwest::Method::POST
                    } else {
                        reqwest::Method::GET
                    };
                    let mode = if method == reqwest::Method::GET {
                        "detail"
                    } else {
                        "index-action"
                    };
                    action = Some((
                        method,
                        format!("/{}/{}", self.index, suffix),
                        String::new(),
                        mode,
                    ));
                }
            }
            for (label, operation) in [
                (t!("common.close"), "close"),
                (t!("es.indices.delete"), "delete"),
            ] {
                if ui
                    .add_enabled(safe_index(&self.index), egui::Button::new(label))
                    .clicked()
                {
                    self.pending_target = self.index.clone();
                    self.pending = Some(operation.into());
                }
            }
        });
        action
    }

    fn alias_row(&mut self, ui: &mut Ui) -> Option<Call> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(field(&mut self.alias, &t!("es.indices.alias"), 170.0));
            for (label, verb) in [
                (t!("es.indices.add_alias"), "add"),
                (t!("es.indices.remove_alias"), "remove"),
            ] {
                if ui
                    .add_enabled(
                        safe_index(&self.index) && safe_index(&self.alias),
                        egui::Button::new(label),
                    )
                    .clicked()
                {
                    let resource = json!({"index": self.index, "alias": self.alias});
                    let body = json!({"actions": [{ (verb): resource }]}).to_string();
                    action = Some((
                        reqwest::Method::POST,
                        "/_aliases".into(),
                        body,
                        "index-action",
                    ));
                }
            }
        });
        action
    }

    /// Confirmation before closing or deleting an index.
    fn index_confirmation(&mut self, ui: &mut Ui) -> Option<Call> {
        let operation = self.pending.clone()?;
        if operation == "document" {
            return None;
        }
        let mut action = None;
        ui.group(|ui| {
            let question = if operation == "delete" {
                "es.indices.confirm_delete"
            } else {
                "es.indices.confirm_close"
            };
            ui.label(t!(
                question,
                index = self.pending_target,
                cluster = self.environment
            ));
            if ui.button(t!("es.indices.confirm")).clicked() {
                let (method, suffix) = if operation == "delete" {
                    (reqwest::Method::DELETE, "")
                } else {
                    (reqwest::Method::POST, "/_close")
                };
                action = Some((
                    method,
                    format!("/{}{suffix}", self.pending_target),
                    String::new(),
                    "index-action",
                ));
                self.pending = None;
            }
            if ui.button(t!("common.cancel")).clicked() {
                self.pending = None;
            }
        });
        action
    }

    /// The indices that match the filter, by name; a click selects one.
    fn index_table(&mut self, ui: &mut Ui) {
        let Some(items) = self.data.as_array() else {
            return;
        };
        let mut rows: Vec<_> = items
            .iter()
            .filter(|item| {
                item["index"].as_str().is_some_and(|name| {
                    let name = name.to_lowercase();
                    self.index_filter
                        .split_whitespace()
                        .all(|word| name.contains(&word.to_lowercase()))
                })
            })
            .collect();
        rows.sort_by(|a, b| a["index"].as_str().cmp(&b["index"].as_str()));
        if rows.is_empty() {
            ui.label(t!("es.indices.no_match"));
            return;
        }
        let mut picked = None;
        table(
            ui,
            "elastic-indices",
            &[
                t!("es.indices.col_index"),
                t!("es.indices.col_health"),
                t!("es.indices.col_state"),
                t!("es.indices.col_primaries"),
                t!("es.indices.col_replicas"),
                t!("es.indices.col_documents"),
                t!("es.indices.col_size"),
            ],
            |ui| {
                for row in rows {
                    let name = row["index"].as_str().unwrap_or_default();
                    if ui.selectable_label(self.index == name, name).clicked() {
                        picked = Some(name.to_owned());
                    }
                    let health = row["health"].as_str().unwrap_or("—");
                    ui.label(RichText::new(health).color(health_color(health)));
                    for key in ["status", "pri", "rep", "docs.count", "store.size"] {
                        text_cell(ui, row, key);
                    }
                    ui.end_row();
                }
            },
        );
        if let Some(name) = picked {
            self.index = name;
            self.pending = None;
            self.index_detail = Value::Null;
        }
    }

    fn search_bar(&mut self, ui: &mut Ui, hits: &[Value]) -> Option<SearchAction> {
        let mut search = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(field(&mut self.index, &t!("es.search.target"), 200.0));
            for (json_mode, label) in [
                (false, t!("es.search.query_string")),
                (true, t!("es.search.query_dsl")),
            ] {
                if ui
                    .add(crate::theme::toggle(
                        RichText::new(label),
                        self.search_json == json_mode,
                        6,
                    ))
                    .clicked()
                {
                    self.search_json = json_mode;
                }
            }
        });
        let submit = if self.search_json {
            ui.add(
                crate::theme::textarea(&mut self.filter)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(r#"{"match_all": {}}"#)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            false
        } else {
            let response = ui.add(field(
                &mut self.filter,
                &t!("es.search.lucene_hint"),
                f32::INFINITY,
            ));
            response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
        };
        ui.horizontal_wrapped(|ui| {
            ui.add(field(&mut self.field_filter, &t!("es.search.field"), 155.0));
            ui.add(field(&mut self.field_value, &t!("es.search.value"), 155.0));
            if primary(ui, &t!("es.search.search")).clicked() || submit {
                search = Some(SearchAction::Run(0));
            }
            if ui.button(t!("es.search.open_rest")).clicked() {
                search = Some(SearchAction::OpenRest);
            }
            let page = self.search_page;
            if ui.add_enabled(page > 0, egui::Button::new("←")).clicked() {
                search = Some(SearchAction::Run(page - 1));
            }
            ui.label(t!("es.search.page", n = page + 1));
            if ui
                .add_enabled(hits.len() == 50 && page < 199, egui::Button::new("→"))
                .clicked()
            {
                search = Some(SearchAction::Run(page + 1));
            }
        });
        search
    }

    fn search_results(&mut self, ui: &mut Ui, response: &Value, hits: &[Value]) {
        card(ui, |ui| {
            section_title(ui, &t!("es.search.results"));
            if response.is_null() {
                ui.label(t!("es.search.run_hint"));
                return;
            }
            let total = &response["hits"]["total"];
            if let Some(count) = total["value"].as_u64().or_else(|| total.as_u64()) {
                let prefix = if total["relation"] == "gte" {
                    "≥ "
                } else {
                    ""
                };
                ui.label(format!(
                    "{prefix}{}",
                    crate::i18n::plural("es.search.hits", count)
                ));
            }
            if hits.is_empty() {
                ui.label(t!("es.search.no_results"));
                return;
            }
            self.column_picker(ui, hits);
            ui.horizontal(|ui| {
                if ui.button(t!("es.search.copy_json")).clicked() {
                    if let Ok(json) = serde_json::to_string_pretty(hits) {
                        ui.ctx().copy_text(json);
                    }
                }
            });
            self.hit_list(ui, hits);
        });
    }

    fn edit_document(&mut self, ui: &mut Ui) -> Option<Call> {
        card(ui, |ui| {
            section_title(ui, &t!("es.document.title"));
            self.document_editor(ui)
                .or_else(|| self.document_confirmation(ui))
        })
    }

    /// The search for the current page: JSON DSL as written, or a query string, narrowed
    /// by the field filter.
    fn search_call(&self, page: usize) -> Result<Call, String> {
        let target = self.index.trim();
        if !valid_search_target(target) {
            return Err(t!("es.error.search_target").into_owned());
        }
        let mut body = serde_json::Map::new();
        let mut query = if self.search_json && !self.filter.trim().is_empty() {
            let input = serde_json::from_str::<serde_json::Map<String, Value>>(&self.filter)
                .map_err(|error| t!("es.error.query_dsl", error = error).into_owned())?;
            if input.contains_key("query") {
                body = input;
                body.remove("query").unwrap_or(Value::Null)
            } else {
                Value::Object(input)
            }
        } else if self.filter.trim().is_empty() {
            json!({"match_all": {}})
        } else {
            json!({"query_string": {"query": self.filter}})
        };
        let field = self.field_filter.trim();
        if !field.is_empty() {
            query = json!({"bool": {
                "must": [query],
                "filter": [{"match": {(field): self.field_value}}],
            }});
        }
        body.insert("query".into(), query);
        body.insert("from".into(), json!(page * 50));
        body.insert("size".into(), json!(50));
        body.insert("version".into(), json!(true));
        body.insert("seq_no_primary_term".into(), json!(true));
        let mode = if body
            .get("_source")
            .is_none_or(|value| value.as_bool() == Some(true))
        {
            "documents"
        } else {
            "documents-filtered"
        };
        Ok((
            reqwest::Method::POST,
            format!("/{target}/_search"),
            Value::Object(body).to_string(),
            mode,
        ))
    }

    /// Includes fields found in any document on the current page.
    fn column_picker(&mut self, ui: &mut Ui, hits: &[Value]) {
        let fields: std::collections::BTreeSet<_> = hits
            .iter()
            .filter_map(|hit| hit["_source"].as_object())
            .flat_map(|source| source.keys())
            .collect();
        egui::CollapsingHeader::new(t!("es.search.columns"))
            .id_salt("es_result_columns")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for field in fields {
                        let mut checked = self.columns.contains(field);
                        if ui.checkbox(&mut checked, field).changed() {
                            if checked {
                                self.columns.push(field.clone());
                            } else {
                                self.columns.retain(|name| name != field);
                            }
                        }
                    }
                });
            });
    }

    fn hit_list(&mut self, ui: &mut Ui, hits: &[Value]) {
        let mut headers = vec!["_id", "_index"];
        headers.extend(self.columns.iter().map(String::as_str));
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("elastic-hit-list")
            .max_height(380.0)
            .show(ui, |ui| {
                table(ui, "elastic-hits", &headers, |ui| {
                    for hit in hits {
                        let id = hit["_id"].as_str().unwrap_or_default();
                        let index = hit["_index"].as_str().unwrap_or_default();
                        let selected = self.document_id == id && self.selected_index == index;
                        if ui.selectable_label(selected, id).clicked() {
                            picked = Some(hit);
                        }
                        table_value(ui, index);
                        for name in &self.columns {
                            let value = &hit["_source"][name];
                            if let Some(text) = value.as_str() {
                                table_value(ui, text);
                            } else {
                                table_value(ui, &value.to_string());
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        if let Some(hit) = picked {
            self.select_document(hit);
        }
    }

    fn select_document(&mut self, hit: &Value) {
        let Some(preview) = document::Preview::from_hit(hit) else {
            return;
        };
        self.pending = None;
        self.document_id = preview.id.clone();
        self.selected_index = preview.index.clone();
        self.document = preview.source().unwrap_or("null").into();
        self.seq = preview.edit_version();
        self.selected_source_complete =
            self.search_source == SearchSource::Full && hit["_source"].is_object();
        self.document_preview = Some(preview);
    }

    fn can_save_selected(&self) -> bool {
        self.seq.is_some() && self.selected_source_complete
    }

    /// The document's JSON and id, with Add, Save (only at the version that was read)
    /// and Delete, which asks first.
    fn document_editor(&mut self, ui: &mut Ui) -> Option<Call> {
        if self.seq.is_some() {
            ui.label(
                RichText::new(t!("es.document.index", index = self.selected_index))
                    .color(pal().muted),
            );
        }
        ui.add(
            crate::theme::textarea(&mut self.document)
                .font(egui::TextStyle::Monospace)
                .desired_rows(10)
                .desired_width(f32::INFINITY),
        );
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(field(&mut self.document_id, &t!("es.document.id"), 170.0))
                .changed()
            {
                self.seq = None;
                self.pending = None;
            }
            if ui
                .add_enabled(
                    safe_index(&self.index) && !self.document_id.is_empty(),
                    egui::Button::new(t!("es.document.add")),
                )
                .clicked()
            {
                action = Some((
                    reqwest::Method::PUT,
                    format!(
                        "/{}/_create/{}",
                        self.index,
                        encode_segment(&self.document_id)
                    ),
                    self.document.clone(),
                    "action",
                ));
            }
            let mut save = ui
                .add_enabled_ui(self.can_save_selected(), |ui| {
                    primary(ui, &t!("es.document.save_selected"))
                })
                .inner;
            if self.seq.is_some() && !self.selected_source_complete {
                save = save.on_disabled_hover_text(t!("es.document.incomplete_source"));
            }
            if save.clicked() {
                match self.versioned_path() {
                    Some(path) => {
                        action =
                            Some((reqwest::Method::PUT, path, self.document.clone(), "action"));
                    }
                    None => {
                        self.status = t!("es.document.no_version").into_owned();
                    }
                }
            }
            if ui
                .add_enabled(
                    self.seq.is_some(),
                    egui::Button::new(t!("es.document.delete_selected")),
                )
                .clicked()
            {
                self.pending = Some("document".into());
            }
        });
        action
    }

    fn document_confirmation(&mut self, ui: &mut Ui) -> Option<Call> {
        if self.pending.as_deref() != Some("document") {
            return None;
        }
        let mut action = None;
        ui.label(t!(
            "es.document.confirm_question",
            id = self.document_id,
            index = self.selected_index
        ));
        if ui.button(t!("es.document.confirm")).clicked() {
            action = self
                .versioned_path()
                .map(|path| (reqwest::Method::DELETE, path, String::new(), "action"));
            self.pending = None;
        }
        if ui.button(t!("common.cancel")).clicked() {
            self.pending = None;
        }
        action
    }

    /// The selected document's path, conditional on the version it was read at.
    fn versioned_path(&self) -> Option<String> {
        let (seq, term) = self.seq?;
        Some(format!(
            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
            self.selected_index,
            encode_segment(&self.document_id)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io, path::Path};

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
            "Active  1",
            "Unassigned  1",
            "Other  1",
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
    fn search_patterns_are_read_only_targets() -> Result<(), String> {
        let panel = Panel {
            index: "logs-*,catalog".into(),
            filter: "{}".into(),
            search_json: true,
            ..Panel::default()
        };
        let (method, path, body, _) = panel.search_call(1)?;
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(path, "/logs-*,catalog/_search");
        assert!(body.contains(r#""from":50"#));
        assert!(body.contains(r#""version":true"#));
        assert!(body.contains(r#""seq_no_primary_term":true"#));
        assert!(!safe_index("logs-*"));
        for invalid in ["", "a,,b", "../a", "a?x", "a%2fb", "a,-b", "a#b"] {
            assert!(!valid_search_target(invalid), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn saving_requires_a_complete_source_but_deletion_only_requires_a_version() {
        let mut panel = Panel {
            index: "catalog".into(),
            search_json: true,
            filter: r#"{"query":{"match_all":{}},"_source":["title"]}"#.into(),
            ..Panel::default()
        };
        assert_eq!(
            panel.search_call(0).expect("valid search").3,
            "documents-filtered"
        );
        let mut hit = json!({
            "_index": "catalog",
            "_id": "article",
            "_seq_no": 1,
            "_primary_term": 1,
        });
        panel.select_document(&hit);
        assert!(!panel.can_save_selected());
        assert!(panel.versioned_path().is_some());

        hit["_source"] = json!({"title": "Article"});
        panel.search_source = SearchSource::Filtered;
        panel.select_document(&hit);
        assert!(!panel.can_save_selected());
        assert!(panel.versioned_path().is_some());

        panel.search_source = SearchSource::Full;
        panel.select_document(&hit);
        assert!(panel.can_save_selected());
    }

    #[test]
    fn document_preview_shows_one_hit_and_leaves_search_results_available() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        let hit = json!({
            "_index": "prod_search",
            "_id": "article-42",
            "_source": {"title": "Article title"},
            "_version": 4,
            "_seq_no": 1827,
            "_primary_term": 1,
        });
        let panel = &mut app.elastic_workspace;
        panel.data = json!({"hits": {"hits": [hit, {"_id": "other-hit"}]}});
        panel.search_page = 2;
        panel.select_document(&hit);

        assert_eq!(
            panel.versioned_path().as_deref(),
            Some("/prod_search/_doc/article-42?if_seq_no=1827&if_primary_term=1")
        );
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.elastic_documents_ui(ui, ctx));
            })
        };
        let output = frame(Vec::new());
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        let labels: Vec<_> = text.iter().map(|shape| shape.galley.text()).collect();
        let source = "{\n  \"title\": \"Article title\"\n}";
        for expected in ["Article title", source, "_version", "1827"] {
            assert!(labels.contains(&expected), "{labels:?}");
        }
        assert!(!labels.contains(&"other-hit"));

        let click = |label: &str| {
            let shape = text
                .iter()
                .find(|shape| shape.galley.text() == label)
                .expect("button label is visible");
            let pos = shape.pos + shape.galley.size() / 2.0;
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        };
        let copied = frame(click(&t!("es.preview.copy_json")));
        assert!(copied
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText(source.into())));
        frame(click(&t!("es.preview.back")));
        assert!(app.elastic_workspace.document_preview.is_none());
        assert_eq!(app.elastic_workspace.search_page, 2);
        assert_eq!(
            app.elastic_workspace.data["hits"]["hits"][1]["_id"],
            "other-hit"
        );
    }

    #[test]
    fn document_ids_are_single_path_segments() {
        let id = encode_segment("a/b ?#");
        let url = elasticsearch::endpoint("http://localhost:9200", &format!("/products/_doc/{id}"))
            .unwrap();
        assert_eq!(url.path(), "/products/_doc/a%2Fb%20%3F%23");
    }
}
