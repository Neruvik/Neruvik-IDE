mod analysis;
mod connection;
mod dashboard;
mod document;
mod indices;
mod layout;
mod plugin_view;
mod queries;
mod rest;

use super::{
    App, Color32, Context, Frame, Instant, Receiver, RichText, Stroke, TryRecvError, Ui, Value,
    Workspace, chrome, json, mpsc, pal, tools,
};
use crate::elasticsearch::{self, Auth};

use neruvik_plugin_api::{
    elastic::{DIAGNOSTICS_VIEW, Diagnostic, NAVIGATION_VIEW, Page},
    ui::{Action as PluginAction, ControlKind, Event, View},
};
use std::borrow::Cow;

type RequestResult = Result<(elasticsearch::HttpResponse, u128, indices::Supplement), String>;

pub struct Panel {
    environment: String,
    page: Page,
    navigation: plugin_view::PluginView,
    draft: elasticsearch::Config,
    secret: String,
    rest: rest::Console,
    queries: queries::Workbench,
    query_call: Option<Call>,
    query_curl: String,
    analysis: analysis::Analysis,
    connection: connection::Test,
    diagnostic: Option<Diagnostic>,
    diagnostics_view: plugin_view::PluginView,
    response: String,
    status: String,
    data: Value,
    indices: indices::View,
    index: String,
    filter: String,
    alias: String,
    search_json: bool,
    other_search: String,
    search_size: usize,
    field_filter: String,
    field_value: String,
    search_page: usize,
    requested_search_page: usize,
    requested_search_size: usize,
    last_search_size: usize,
    search_source: SearchSource,
    columns: Vec<String>,
    document_preview: Option<document::Preview>,
    document: String,
    document_id: String,
    document_routing: String,
    document_edit: Option<DocumentEdit>,
    selected_index: String,
    seq: Option<(i64, i64)>,
    selected_source_complete: bool,
    pending: Option<String>,
    pending_target: String,
    job: Option<Receiver<RequestResult>>,
    mode: String,
    dashboard: dashboard::Dashboard,
    reload_indices: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            environment: String::new(),
            page: Page::Overview,
            navigation: plugin_view::PluginView::new(NAVIGATION_VIEW),
            draft: elasticsearch::Config::default(),
            secret: String::new(),
            rest: rest::Console::default(),
            queries: queries::Workbench::default(),
            query_call: None,
            query_curl: String::new(),
            analysis: analysis::Analysis::default(),
            connection: connection::Test::default(),
            diagnostic: None,
            diagnostics_view: plugin_view::PluginView::new(DIAGNOSTICS_VIEW),
            response: String::new(),
            status: String::new(),
            data: Value::Null,
            indices: indices::View::default(),
            index: String::new(),
            filter: String::new(),
            alias: String::new(),
            search_json: false,
            other_search: String::new(),
            search_size: 50,
            field_filter: String::new(),
            field_value: String::new(),
            search_page: 0,
            requested_search_page: 0,
            requested_search_size: 50,
            last_search_size: 50,
            search_source: SearchSource::Full,
            columns: Vec::new(),
            document_preview: None,
            document: "{}".into(),
            document_id: String::new(),
            document_routing: String::new(),
            document_edit: None,
            selected_index: String::new(),
            seq: None,
            selected_source_complete: false,
            pending: None,
            pending_target: String::new(),
            job: None,
            mode: String::new(),
            dashboard: dashboard::Dashboard::default(),
            reload_indices: false,
        }
    }
}

impl Panel {
    pub(super) fn is_open(&self) -> bool {
        !self.environment.is_empty()
    }

    fn apply_response(
        &mut self,
        elapsed: u128,
        supplement: indices::Supplement,
        call: Option<&Call>,
    ) {
        let value: Value = match serde_json::from_str(&self.response) {
            Ok(value) => value,
            Err(error) => {
                self.status = t!("es_dashboard.invalid_json", error = error).into_owned();
                return;
            }
        };
        match self.mode.as_str() {
            "indices" => self.indices.set_list(value, supplement),
            "index-detail" => {
                self.queries
                    .remember_mapping(&self.index, &value[&self.index]["mappings"]);
                self.indices.set_detail(&value, supplement);
            }
            "index-action" => self.reload_indices = true,
            "document-create" | "document-update" | "document-delete" => {
                let key = match self.mode.as_str() {
                    "document-create" => "es.document.created",
                    "document-update" => "es.document.updated",
                    _ => "es.document.deleted",
                };
                self.status = t!(key).into_owned();
                self.close_document();
                self.data = Value::Null;
                self.search_page = 0;
            }
            "query" | "profile" => {
                if let Some(call) = call {
                    let result = queries::ResultView::new(
                        value,
                        call,
                        elapsed,
                        self.response.clone(),
                        std::mem::take(&mut self.query_curl),
                    );
                    if self.mode == "profile" {
                        self.analysis.complete(result);
                    } else {
                        self.queries.complete(result);
                    }
                }
            }
            "explain" => self.analysis.set_explanation(value),
            "documents" | "documents-filtered" => {
                self.search_page = self.requested_search_page;
                self.last_search_size = self.requested_search_size;
                self.search_source = if self.mode == "documents" {
                    SearchSource::Full
                } else {
                    SearchSource::Filtered
                };
                if self.columns.is_empty()
                    && let Some(fields) = value["hits"]["hits"][0]["_source"].as_object()
                {
                    self.columns = fields.keys().take(4).cloned().collect();
                }
                self.data = value;
            }
            _ => self.data = value,
        }
    }

    fn header(&self, ui: &mut Ui, environments: &[String]) -> Option<String> {
        let mut selected = self.environment.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(t!("es.environment")).color(pal().muted));
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                egui::ComboBox::from_id_salt("elastic-environment")
                    .width(100.0)
                    .selected_text(&selected)
                    .show_ui(ui, |ui| {
                        for name in environments {
                            ui.selectable_value(&mut selected, name.clone(), name);
                        }
                    });
            });
            if let Some(version) = &self.dashboard.version {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, pal().green);
                ui.label(RichText::new(format!("Elasticsearch {version}")).color(pal().muted));
                ui.add(egui::Label::new(self.dashboard.name()).truncate());
            }
        });
        (selected != self.environment).then_some(selected)
    }
}

impl App {
    pub(super) fn open_elastic_workspace(&mut self, ctx: &Context) {
        if !self.preferences.elasticsearch_enabled {
            return;
        }
        if !self.elastic_workspace.is_open() {
            self.select_elastic_environment(self.environment.clone(), ctx);
        }
        self.show_tool(tools::Tool::Elasticsearch);
    }

    pub(super) fn configure_elastic_environment(&mut self, ctx: &Context) {
        if !self.preferences.elasticsearch_enabled {
            return;
        }
        self.select_elastic_environment(self.environment.clone(), ctx);
        self.show_tool(tools::Tool::Elasticsearch);
    }

    fn select_elastic_environment(&mut self, environment: String, ctx: &Context) {
        self.close_elastic_views();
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
        mode: &'static str,
    ) {
        let window = &mut self.elastic_workspace;
        if !self.preferences.elasticsearch_enabled || window.job.is_some() {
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
        let client = self.elastic_host.client();
        std::thread::spawn(move || {
            let result = (|| {
                let secret = elasticsearch::read_secret(&config, &root, &environment)?;
                let start = Instant::now();
                let response = elasticsearch::request_with_headers(
                    &client,
                    &config,
                    secret.as_deref(),
                    &method,
                    &path,
                    &body,
                )?;
                let elapsed = start.elapsed().as_millis();
                let supplement = if response.success() || mode == "index-detail" {
                    indices::supplement(&client, &config, secret.as_deref(), mode, &path)
                } else {
                    indices::Supplement::None
                };
                Ok((response, elapsed, supplement))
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
        w.connection.poll();
        let Some(result) = w.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err(t!("es.job_lost").into_owned())),
            Err(TryRecvError::Empty) => None,
        }) else {
            return;
        };
        w.job = None;
        let call = w.query_call.take();
        match result {
            Ok((response, elapsed, supplement)) => {
                if w.mode == "rest" {
                    w.rest.complete(response, elapsed);
                    return;
                }
                let success = response.success();
                w.status = if matches!(
                    w.mode.as_str(),
                    "query" | "profile" | "explain" | "documents" | "documents-filtered"
                ) {
                    format!("HTTP {} · {elapsed} ms", response.code)
                } else {
                    format!("HTTP {}", response.code)
                };
                w.response = response.body;
                if success {
                    w.apply_response(elapsed, supplement, call.as_ref());
                } else if w.mode == "query" {
                    let body = serde_json::from_str::<Value>(&w.response).unwrap_or_default();
                    let error = &body["error"];
                    let reason = error["root_cause"][0]["reason"]
                        .as_str()
                        .or_else(|| error["reason"].as_str())
                        .or_else(|| error.as_str())
                        .unwrap_or(&w.status);
                    w.queries
                        .fail(t!("es.queries.error", reason = reason).into_owned());
                } else if w.mode == "index-detail" {
                    w.queries.remember_mapping(&w.index, &Value::Null);
                    w.indices.set_detail(&Value::Null, supplement);
                }
            }
            Err(error) if w.mode == "rest" => w.rest.status = error,
            Err(error) => w.status = error,
        }
    }

    pub(super) fn elastic_workspace_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let environments = workspace.settings.environment_names();
        layout::compact(ui);
        let environment = Frame::new()
            .fill(pal().panel)
            .inner_margin(egui::Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                self.elastic_workspace.header(ui, &environments)
            })
            .inner;
        if let Some(environment) = environment {
            self.select_elastic_environment(environment, ctx);
        }

        if let Some(page) = self.elastic_navigation(ui) {
            self.select_elastic_page(page, ctx);
        }

        egui::ScrollArea::vertical()
            .id_salt((
                "elastic-content",
                self.elastic_workspace.page,
                self.elastic_workspace.document_preview.is_some(),
                self.elastic_workspace.document_edit.is_some(),
            ))
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        let panel = &mut self.elastic_workspace;
                        let title = match panel.page {
                            Page::Overview => t!("es.nav.overview"),
                            Page::Indices => t!("es.page.indices"),
                            Page::Documents => t!("es.page.documents"),
                            Page::Queries => t!("es.page.queries"),
                            Page::Analysis => t!("es.page.analysis"),
                            Page::Rest => t!("es.page.rest"),
                            Page::Diagnostics => t!("es.page.diagnostics"),
                            Page::Settings => t!("es.page.settings"),
                        };
                        if !matches!(panel.page, Page::Overview | Page::Queries | Page::Indices) {
                            ui.label(RichText::new(title).strong().size(19.0));
                        }
                        if panel.page != Page::Rest
                            && !(panel.page == Page::Indices && panel.status.starts_with("HTTP 2"))
                            && !panel.status.is_empty()
                        {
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
                            Page::Queries => self.elastic_queries_ui(ui, ctx),
                            Page::Analysis => self.elastic_analysis_ui(ui, ctx),
                            Page::Rest => self.elastic_rest_ui(ui, ctx),
                            Page::Diagnostics => self.elastic_diagnostics_ui(ui, ctx),
                        }
                    });
            });
    }

    fn elastic_navigation(&mut self, ui: &mut Ui) -> Option<Page> {
        let client = self.elastic_host.client();
        let status = self.elastic_host.status();
        let panel = &mut self.elastic_workspace;
        let nav = Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let page = panel.page;
                let action = panel.navigation.show_with(
                    ui,
                    &client,
                    &status,
                    panel.job.is_some(),
                    |_, ui, view, enabled| navigation_event(ui, view, page, enabled),
                );
                if let Some(PluginAction::OpenElasticsearchPage { page: picked }) = action {
                    return (picked != page).then_some(picked);
                }
                // Connection settings stay reachable when the worker cannot mount a view.
                if matches!(
                    status,
                    neruvik_plugin_host::Status::Failed(_) | neruvik_plugin_host::Status::Stopped
                ) && page != Page::Settings
                    && layout::tab(ui, &t!("es.nav.connection"), false).clicked()
                {
                    return Some(Page::Settings);
                }
                None
            });
        chrome::bottom_border(ui, nav.response.rect, pal().line);
        nav.inner
    }

    fn select_elastic_page(&mut self, page: Page, ctx: &Context) {
        let client = self.elastic_host.client();
        if page != Page::Rest {
            self.elastic_workspace.rest.close(client.clone());
        }
        if page != Page::Diagnostics {
            self.elastic_workspace.diagnostics_view.close(client);
        }
        let panel = &mut self.elastic_workspace;
        panel.page = page;
        panel.pending = None;
        panel.close_document();
        if page == Page::Indices {
            panel.indices.clear_selection();
        }
        panel.data = Value::Null;
        panel.status.clear();
        if page == Page::Documents {
            panel.search_page = 0;
        }
        match page {
            Page::Overview if self.elastic_workspace.dashboard.ready() => {
                self.start_elastic_dashboard(ctx);
            }
            Page::Indices => self.load_elastic_indices(ctx),
            Page::Queries => self.elastic_workspace.queries.reload_saved(),
            _ => {}
        }
    }

    fn start_elastic_dashboard(&mut self, ctx: &Context) {
        if !self.preferences.elasticsearch_enabled {
            return;
        }
        let panel = &mut self.elastic_workspace;
        if let Some(workspace) = &self.workspace
            && let Some(config) = workspace.settings.elasticsearch.get(&panel.environment)
        {
            panel.dashboard.start(
                ctx,
                self.elastic_host.client(),
                config.clone(),
                workspace.root().to_path_buf(),
                panel.environment.clone(),
            );
        }
    }

    fn elastic_overview_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let config = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.elasticsearch.get(&panel.environment));
        let Some(config) = config else {
            ui.label(t!("es.configure_address"));
            return;
        };
        let action = panel.dashboard.show(ui, config);
        let refresh = action.refresh || panel.dashboard.ready();
        panel.dashboard.repaint_after(ctx);
        if refresh {
            self.start_elastic_dashboard(ctx);
        }
        if action.diagnostics {
            self.select_elastic_page(Page::Diagnostics, ctx);
        } else if action.indices {
            self.select_elastic_page(Page::Indices, ctx);
        } else if let Some(index) = action.index.filter(|name| concrete_index(name)) {
            self.elastic_workspace.page = Page::Indices;
            self.elastic_workspace.pending = None;
            self.elastic_workspace.indices.select_from_dashboard(index);
            self.load_elastic_indices(ctx);
        }
    }

    fn elastic_documents_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let split = ui.available_width() >= 920.0;
        if !split
            && (self.elastic_workspace.document_preview.is_some()
                || self.elastic_workspace.document_edit.is_some())
        {
            self.elastic_document_detail_ui(ui, ctx, false);
            return;
        }
        let panel = &mut self.elastic_workspace;
        let hits_data = std::mem::take(&mut panel.data);
        let hits = queries::hits(&hits_data);
        let busy = panel.job.is_some();
        let search = ui
            .add_enabled_ui(!busy, |ui| card(ui, |ui| panel.search_bar(ui, hits)))
            .inner;
        if split {
            ui.columns(2, |cols| {
                cols[0].add_enabled_ui(!busy, |ui| {
                    self.elastic_workspace.search_results(ui, &hits_data, hits);
                });
                if self.elastic_workspace.document_preview.is_some()
                    || self.elastic_workspace.document_edit.is_some()
                {
                    self.elastic_document_detail_ui(&mut cols[1], ctx, true);
                }
            });
        } else {
            ui.add_enabled_ui(!busy, |ui| panel.search_results(ui, &hits_data, hits));
        }
        self.elastic_workspace.data = hits_data;
        let panel = &mut self.elastic_workspace;
        if let Some(search) = search {
            match search {
                SearchAction::Run(page) => self.run_elastic_search(ctx, page),
                SearchAction::OpenRest => match panel.search_call(panel.search_page) {
                    Ok((method, path, body, _)) => {
                        let body = serde_json::from_str::<Value>(&body)
                            .ok()
                            .and_then(|value| serde_json::to_string_pretty(&value).ok())
                            .unwrap_or(body);
                        match panel.rest.set_query(&format!("{method} {path}\n{body}")) {
                            Ok(()) => self.select_elastic_page(Page::Rest, ctx),
                            Err(error) => panel.status = error,
                        }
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
                panel.close_document();
                panel.requested_search_page = page;
                panel.requested_search_size = panel.search_size;
                self.elastic_workspace_request(ctx, method, path, body, mode);
            }
            Err(error) => panel.status = error,
        }
    }

    fn elastic_diagnostics_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.elastic_workspace.dashboard.diagnostics(ui) {
            self.start_elastic_dashboard(ctx);
        }
        let panel = &mut self.elastic_workspace;
        let client = self.elastic_host.client();
        let status = self.elastic_host.status();
        let call = card(ui, |ui| {
            panel
                .diagnostics_view
                .show(ui, &client, &status, panel.job.is_some())
        });
        if let Some(PluginAction::ElasticsearchDiagnostic { diagnostic, path }) = call {
            panel.diagnostic = Some(diagnostic);
            panel.data = Value::Null;
            self.elastic_workspace_request(
                ctx,
                reqwest::Method::GET,
                path,
                String::new(),
                "diagnostics",
            );
        } else if let Some(diagnostic) = panel.diagnostic.filter(|_| !panel.data.is_null()) {
            card(ui, |ui| {
                section_title(ui, &diagnostic_title(diagnostic));
                if let Some(tasks) = panel.data["tasks"].as_array() {
                    ui.strong(t!("es.diagnostics.queue_size", count = tasks.len()));
                }
                if let Some(reason) = panel.data["allocate_explanation"].as_str() {
                    ui.colored_label(pal().amber, reason);
                }
                show_data(ui, &panel.data);
            });
        }
    }

    pub(super) fn close_elastic_views(&mut self) {
        let client = self.elastic_host.client();
        self.elastic_workspace.navigation.close(client.clone());
        self.elastic_workspace.rest.close(client.clone());
        self.elastic_workspace.diagnostics_view.close(client);
    }

    fn elastic_rest_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let root = self.workspace.as_ref().map(Workspace::root);
        let Some(query) = panel
            .rest
            .show(ui, root, &self.elastic_host, panel.job.is_some())
        else {
            return;
        };
        match elasticsearch::parse_query(&query) {
            Ok((method, path, body)) => {
                let curl = self
                    .workspace
                    .as_ref()
                    .and_then(|workspace| workspace.settings.elasticsearch.get(&panel.environment))
                    .and_then(|config| elasticsearch::curl(config, &method, &path, &body).ok())
                    .unwrap_or_default();
                panel.rest.record(query, curl);
                self.elastic_workspace_request(ctx, method, path, body, "rest");
            }
            Err(error) => panel.rest.status = error,
        }
    }
}

fn field<'a>(text: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    crate::theme::input(text)
        .font(egui::FontId::proportional(12.0))
        .margin(egui::Margin::symmetric(7, 4))
        .min_size(egui::vec2(0.0, 25.0))
        .hint_text(hint)
        .desired_width(width)
}

fn index_target<'a>(
    ui: &mut Ui,
    id: &str,
    target: &mut String,
    names: impl Iterator<Item = &'a str>,
    width: f32,
) {
    ui.add(field(target, &t!("es.search.target"), width));
    egui::ComboBox::from_id_salt(id)
        .width(28.0)
        .selected_text("")
        .show_ui(ui, |ui| {
            ui.selectable_value(target, "*".into(), t!("es_dashboard.all_indices"));
            for name in names {
                if ui.selectable_label(target == name, name).clicked() {
                    name.clone_into(target);
                }
            }
        });
}

fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(crate::theme::primary(egui::Button::new(label)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchSource {
    Full,
    Filtered,
}

#[derive(Clone, Copy, PartialEq)]
enum DocumentEdit {
    New,
    Update,
}

enum SearchAction {
    Run(usize),
    OpenRest,
}

fn navigation_event(ui: &mut Ui, view: &View, page: Page, enabled: bool) -> Option<Event> {
    let active = if page == Page::Diagnostics {
        Page::Overview
    } else {
        page
    };
    let action = ui
        .horizontal_wrapped(|ui| {
            let mut action = None;
            for control in view.sections.iter().flat_map(|section| &section.controls) {
                let ControlKind::Button { label } = &control.kind else {
                    continue;
                };
                if ui
                    .add_enabled_ui(enabled, |ui| {
                        layout::tab(ui, label, active.id() == control.id)
                    })
                    .inner
                    .clicked()
                {
                    action = Some(control.id.clone());
                }
            }
            action
        })
        .inner?;
    Some(Event {
        view: view.id.clone(),
        revision: view.revision,
        action,
        fields: std::collections::BTreeMap::new(),
    })
}

fn diagnostic_title(diagnostic: Diagnostic) -> Cow<'static, str> {
    match diagnostic {
        Diagnostic::Pending => t!("es.diagnostics.pending"),
        Diagnostic::Running => t!("es.diagnostics.tasks"),
        Diagnostic::Recovery => t!("es.diagnostics.recovery"),
        Diagnostic::Allocation => t!("es.diagnostics.allocation"),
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
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        })
        .inner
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

fn copyable_text(ui: &mut Ui, id: &str, text: &str) {
    if ui.button(t!("common.copy")).clicked() {
        ui.ctx().copy_text(text.to_owned());
    }
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, true])
        .max_height(380.0)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).monospace())
                    .selectable(true)
                    .extend(),
            );
        });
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

// Mutations and the details view operate on one concrete index.
fn concrete_index(name: &str) -> bool {
    safe_index(name) && !name.starts_with(['-', '+']) && !name.contains(['<', '>', ':', '|', '"'])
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
            self.indices.clear_selection();
            self.pending = None;
        }
        ui.add_enabled_ui(concrete_index(&self.index), |ui| {
            primary(ui, &t!("es.indices.create"))
        })
        .inner
        .clicked()
        .then(|| {
            (
                reqwest::Method::PUT,
                format!("/{}", encode_segment(&self.index)),
                "{}".into(),
                "index-action",
            )
        })
    }

    /// Index maintenance actions. Closing an index requires confirmation.
    fn index_buttons(&mut self, ui: &mut Ui) -> Option<Call> {
        ui.horizontal_wrapped(|ui| {
            let enabled = concrete_index(&self.index);
            let mut action = None;
            for (label, suffix) in [
                (t!("es.indices.refresh_index"), "_refresh"),
                (t!("common.open"), "_open"),
            ] {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    action = Some((
                        reqwest::Method::POST,
                        format!("/{}/{suffix}", encode_segment(&self.index)),
                        String::new(),
                        "index-action",
                    ));
                }
            }
            if ui
                .add_enabled(enabled, egui::Button::new(t!("common.close")))
                .clicked()
            {
                self.pending_target = self.index.clone();
                self.pending = Some("close".into());
            }
            action
        })
        .inner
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
                        concrete_index(&self.index) && concrete_index(&self.alias),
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
                    format!("/{}{suffix}", encode_segment(&self.pending_target)),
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

    fn search_bar(&mut self, ui: &mut Ui, hits: &[Value]) -> Option<SearchAction> {
        let mut search = None;
        ui.horizontal_wrapped(|ui| {
            index_target(
                ui,
                "es-document-target",
                &mut self.index,
                self.dashboard.index_names(),
                200.0,
            );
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
                    && self.search_json != json_mode
                {
                    self.search_json = json_mode;
                    std::mem::swap(&mut self.filter, &mut self.other_search);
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
            egui::ComboBox::from_id_salt("es-document-page-size")
                .selected_text(t!("es.search.page_size", count = self.search_size))
                .show_ui(ui, |ui| {
                    for size in [5, 10, 25, 50, 100] {
                        if ui
                            .selectable_value(&mut self.search_size, size, size.to_string())
                            .clicked()
                        {
                            search = Some(SearchAction::Run(0));
                        }
                    }
                });
            let page = self.search_page;
            let same_size = self.search_size == self.last_search_size;
            if ui
                .add_enabled(same_size && page > 0, egui::Button::new("←"))
                .clicked()
            {
                search = Some(SearchAction::Run(page - 1));
            }
            ui.label(t!("es.search.page", n = page + 1));
            if ui
                .add_enabled(
                    same_size
                        && hits.len() == self.last_search_size
                        && (page + 2) * self.search_size <= 10_000,
                    egui::Button::new("→"),
                )
                .clicked()
            {
                search = Some(SearchAction::Run(page + 1));
            }
        });
        search
    }

    fn search_results(&mut self, ui: &mut Ui, response: &Value, hits: &[Value]) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                section_title(ui, &t!("es.search.results"));
                if ui
                    .add_enabled(
                        concrete_index(self.index.trim()),
                        egui::Button::new(t!("es.document.new")),
                    )
                    .clicked()
                {
                    self.close_document();
                    self.selected_index = self.index.trim().into();
                    self.document.clear();
                    self.document.push_str("{}");
                    self.document_id.clear();
                    self.document_routing.clear();
                    self.document_edit = Some(DocumentEdit::New);
                }
            });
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
                if ui.button(t!("es.search.copy_json")).clicked()
                    && let Ok(json) = serde_json::to_string_pretty(hits)
                {
                    ui.ctx().copy_text(json);
                }
            });
            self.hit_list(ui, hits);
        });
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
        body.insert("from".into(), json!(page * self.search_size));
        body.insert("size".into(), json!(self.search_size));
        body.insert("version".into(), json!(true));
        body.insert("seq_no_primary_term".into(), json!(true));
        if !body.contains_key("stored_fields") {
            body.insert("stored_fields".into(), json!(["_routing"]));
            body.entry("_source").or_insert(Value::Bool(true));
        }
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

    fn close_document(&mut self) {
        self.document_preview = None;
        self.document_edit = None;
        self.pending = None;
        self.seq = None;
    }

    fn select_document(&mut self, hit: &Value) {
        let Some(preview) = document::Preview::from_hit(hit) else {
            return;
        };
        self.pending = None;
        self.document_id = preview.id.clone();
        self.document_routing = document::routing(hit).unwrap_or_default().into();
        self.selected_index = preview.index.clone();
        self.document = preview.source().unwrap_or("null").into();
        self.seq = preview.edit_version();
        self.selected_source_complete =
            self.search_source == SearchSource::Full && hit["_source"].is_object();
        self.document_preview = Some(preview);
        self.document_edit = None;
    }

    fn can_save_selected(&self) -> bool {
        self.seq.is_some() && self.selected_source_complete
    }

    fn document_editor(&mut self, ui: &mut Ui, edit: DocumentEdit) -> Option<Call> {
        let title = match edit {
            DocumentEdit::New => t!("es.document.new"),
            DocumentEdit::Update => t!("es.document.edit"),
        };
        card(ui, |ui| {
            section_title(ui, &title);
            ui.label(t!("es.document.index", index = self.selected_index));
            if edit == DocumentEdit::New {
                ui.add(field(&mut self.document_id, &t!("es.document.id"), 240.0));
                ui.add(field(
                    &mut self.document_routing,
                    &t!("es.analysis.routing"),
                    180.0,
                ));
            } else {
                ui.label(&self.document_id);
            }
            ui.add(
                crate::theme::textarea(&mut self.document)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(12)
                    .desired_width(f32::INFINITY),
            );
            let (save, cancel) = ui
                .horizontal(|ui| {
                    (
                        primary(ui, &t!("common.save")).clicked(),
                        ui.button(t!("common.cancel")).clicked(),
                    )
                })
                .inner;
            if cancel {
                self.document_edit = None;
            }
            if !save {
                return None;
            }
            if let Err(error) =
                serde_json::from_str::<serde_json::Map<String, Value>>(&self.document)
            {
                self.status = t!("es.document.invalid", error = error).into_owned();
                return None;
            }
            match edit {
                DocumentEdit::New => self.create_document(),
                DocumentEdit::Update => self.versioned_path().map(|path| {
                    (
                        reqwest::Method::PUT,
                        format!("{path}&refresh=wait_for"),
                        self.document.clone(),
                        "document-update",
                    )
                }),
            }
        })
    }

    fn create_document(&self) -> Option<Call> {
        if !concrete_index(&self.selected_index) {
            return None;
        }
        let index = encode_segment(&self.selected_index);
        let id = self.document_id.trim();
        let (method, path) = if id.is_empty() {
            (
                reqwest::Method::POST,
                format!("/{index}/_doc?refresh=wait_for"),
            )
        } else {
            (
                reqwest::Method::PUT,
                format!("/{index}/_create/{}?refresh=wait_for", encode_segment(id)),
            )
        };
        Some((
            method,
            self.with_routing(path),
            self.document.clone(),
            "document-create",
        ))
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
            action = self.versioned_path().map(|path| {
                (
                    reqwest::Method::DELETE,
                    format!("{path}&refresh=wait_for"),
                    String::new(),
                    "document-delete",
                )
            });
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
        if !concrete_index(&self.selected_index) || self.document_id.is_empty() {
            return None;
        }
        Some(self.with_routing(format!(
            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
            encode_segment(&self.selected_index),
            encode_segment(&self.document_id)
        )))
    }

    fn with_routing(&self, mut path: String) -> String {
        if !self.document_routing.is_empty() {
            path.push_str("&routing=");
            path.push_str(&encode_segment(&self.document_routing));
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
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
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| app.workbench(ui));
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
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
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
        for name in [
            "",
            "_all",
            "*",
            "a,b",
            "a/b",
            "a?x",
            "..",
            "a%2fb",
            "-index",
            "+index",
            "<logs-{now/d}>",
            "remote:logs",
        ] {
            assert!(!concrete_index(name), "{name}");
        }
        assert!(concrete_index("products-2026.01"));
        assert!(concrete_index(".ds-logs-2026.01.01-000001"));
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
                    egui::vec2(860.0, 800.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            ctx.run_ui_quiet(input, |ui| {
                let ctx = &ui.ctx().clone();
                egui::CentralPanel::default().show(ui, |ui| app.elastic_documents_ui(ui, ctx));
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
        assert!(
            copied
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(source.into()))
        );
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
