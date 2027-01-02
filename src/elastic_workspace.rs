mod analysis;
mod connection;
mod dashboard;
mod document;
mod edit;
mod indices;
mod layout;
mod queries;
mod rest;
mod search;
mod shards;
mod widgets;

use super::{
    App, Color32, Context, Frame, Instant, Receiver, RichText, Stroke, TryRecvError, Ui, Value,
    Workspace, json, mpsc, pal, tools,
};
use crate::button::ActionButton;
use crate::drop_down::DropDown;
use crate::elasticsearch::{self, Auth};
use crate::message::Message;
use crate::plugin_ui::panel as plugin_view;
use crate::section::SectionHeader;
use crate::tabs::{self, TabStrip};
use crate::theme::text;

use edit::DocumentEdit;
use neruvik_plugin_api::{
    elastic::{
        ANALYSIS_VIEW, DIAGNOSTICS_VIEW, Diagnostic, INDICES_VIEW, NAVIGATION_VIEW, OVERVIEW_VIEW,
        Page, WorkspaceAction, WorkspaceRequest, concrete_index, valid_search_target,
    },
    ui::{Action as PluginAction, ControlKind, Event, View},
};
use search::SearchSource;
use shards::{shard_state_colors, shard_state_index, shards_view};
use std::borrow::Cow;
use widgets::{
    card, copyable_text, field, health_color, health_tone, index_target, primary, section_title,
    show_data,
};

/// How wide the drop-down with the environments is.
const ENVIRONMENT: f32 = 110.0;

/// The least room for the name of the cluster beside it.
const CLUSTER: f32 = 70.0;

/// The selected tab, and the room beside the tabs.
type Strip = (egui::Id, egui::Rect);

type RequestResult = Result<(elasticsearch::HttpResponse, u128, indices::Supplement), String>;

fn elastic_panel(id: &str) -> plugin_view::PluginView {
    plugin_view::PluginView::new(
        id,
        |error| elasticsearch::plugin_error(error.clone()),
        "es.connecting",
    )
}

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
    overview_view: plugin_view::PluginView,
    indices_view: plugin_view::PluginView,
    analysis_view: plugin_view::PluginView,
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
    /// The ID of a document that the search is for, which opens when it is found.
    wanted_document: Option<String>,
    selected_index: String,
    seq: Option<(i64, i64)>,
    selected_source_complete: bool,
    pending: Option<String>,
    pending_target: String,
    job: Option<Receiver<RequestResult>>,
    mode: String,
    dashboard: dashboard::Dashboard,
    reload_indices: bool,
    /// The tab clicked while a request was running; it opens right after it.
    picked_tab: Option<String>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            environment: String::new(),
            page: Page::Overview,
            navigation: elastic_panel(NAVIGATION_VIEW),
            draft: elasticsearch::Config::default(),
            secret: String::new(),
            rest: rest::Console::default(),
            queries: queries::Workbench::default(),
            query_call: None,
            query_curl: String::new(),
            analysis: analysis::Analysis::default(),
            connection: connection::Test::default(),
            diagnostic: None,
            diagnostics_view: elastic_panel(DIAGNOSTICS_VIEW),
            overview_view: elastic_panel(OVERVIEW_VIEW),
            indices_view: elastic_panel(INDICES_VIEW),
            analysis_view: elastic_panel(ANALYSIS_VIEW),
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
            wanted_document: None,
            selected_index: String::new(),
            seq: None,
            selected_source_complete: false,
            pending: None,
            pending_target: String::new(),
            job: None,
            mode: String::new(),
            dashboard: dashboard::Dashboard::default(),
            reload_indices: false,
            picked_tab: None,
        }
    }
}

impl Panel {
    pub(super) fn is_open(&self) -> bool {
        !self.environment.is_empty()
    }

    /// The keys that run what the caret is in were pressed.
    pub(super) fn run_by_keys(&mut self, ctx: &Context) {
        if self.page == Page::Queries {
            self.queries.run_by_keys(ctx);
        }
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
                let found = self.wanted_document.take().and_then(|id| {
                    let mut hits = queries::hits(&value).iter();
                    hits.find(|hit| hit["_id"] == id)
                });
                if let Some(hit) = found {
                    self.select_document(hit);
                }
                self.data = value;
            }
            _ => self.data = value,
        }
    }

    /// The environment, at the right of `place`. Its tooltip has the cluster behind it.
    fn environments(&self, ui: &mut Ui, place: egui::Rect, names: &[String]) -> Option<String> {
        let mut selected = self.environment.clone();
        let place = egui::UiBuilder::new()
            .id_salt("es-environment")
            .max_rect(place.shrink2(egui::vec2(8.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(place, |ui| {
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                let names = names.iter().map(|name| (name.clone(), name));
                let list = DropDown::new(t!("es.environment"), names)
                    .toolbar()
                    .width(ENVIRONMENT)
                    .draw(ui, &selected);
                if let Some(picked) = list.picked {
                    selected = picked;
                }
            });
            // The cluster behind it, when it answers and there is room for its name.
            if let Some(version) = &self.dashboard.version
                && ui.available_width() >= CLUSTER
            {
                ui.add_space(4.0);
                let name = RichText::new(self.dashboard.name()).color(pal().muted);
                ui.add(egui::Label::new(name).truncate())
                    .on_hover_text(format!("Elasticsearch {version}"));
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, pal().green);
            }
        });
        (selected != self.environment).then_some(selected)
    }
}

impl App {
    pub(super) fn open_elastic_workspace(&mut self, ctx: &Context) {
        if !self.elastic_available() {
            return;
        }
        if !self.elastic_workspace.is_open() {
            self.select_elastic_environment(self.environment.clone(), ctx);
        }
        self.show_tool(tools::Tool::Elasticsearch);
    }

    pub(super) fn configure_elastic_environment(&mut self, ctx: &Context) {
        if !self.elastic_available() {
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
            draft: config.unwrap_or_default(),
            ..Panel::default()
        };
        ctx.request_repaint();
    }

    fn elastic_workspace_request(
        &mut self,
        ctx: &Context,
        method: reqwest::Method,
        path: String,
        body: String,
        mode: &'static str,
    ) {
        self.request_elastic_workspace(ctx, method, path, body, mode, indices::Followup::None);
    }

    fn request_elastic_workspace(
        &mut self,
        ctx: &Context,
        method: reqwest::Method,
        path: String,
        body: String,
        mode: &'static str,
        followup: indices::Followup,
    ) {
        if !self.elastic_available() || self.elastic_workspace.job.is_some() {
            return;
        }
        let window = &mut self.elastic_workspace;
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
                let supplement =
                    followup.read(&client, &config, secret.as_deref(), response.success());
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
                    let message = t!("es.queries.error", reason = reason).into_owned();
                    w.queries.fail(message, w.response.clone());
                } else if w.mode == "index-detail" {
                    w.queries.remember_mapping(&w.index, &Value::Null);
                    w.indices.set_detail(&Value::Null, supplement);
                }
            }
            Err(error) if w.mode == "rest" => w.rest.status = error,
            Err(error) if w.mode == "query" => w.queries.fail(error, String::new()),
            Err(error) => w.status = error,
        }
    }

    pub(super) fn elastic_workspace_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let environments = workspace.settings.environment_names();
        layout::compact(ui);
        if self.elastic_workspace.page == Page::Queries {
            // Its parts go up to the line of the tabs.
            ui.spacing_mut().item_spacing.y = 0.0;
        }
        let (page, strip) = self.elastic_navigation(ui);
        // Without the plugin there are no tabs to put it beside.
        let place = strip.as_ref().map_or_else(
            || {
                let size = egui::vec2(ui.available_width(), crate::theme::tab::HEIGHT);
                ui.allocate_exact_size(size, egui::Sense::hover()).0
            },
            |strip| strip.1,
        );
        let panel = &self.elastic_workspace;
        if let Some(environment) = panel.environments(ui, place, &environments) {
            self.select_elastic_environment(environment, ctx);
            return;
        }
        if let Some(page) = page {
            self.select_elastic_page(page, ctx);
        }
        match strip {
            Some((tab, _)) => tabs::panel(ui, tab, |ui| self.elastic_page(ui, ctx)),
            None => self.elastic_page(ui, ctx),
        }
    }

    /// The page that the tabs chose.
    fn elastic_page(&mut self, ui: &mut Ui, ctx: &Context) {
        // It uses the whole height and scrolls its parts.
        if self.elastic_workspace.page == Page::Queries {
            self.elastic_queries_ui(ui, ctx);
            return;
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
                        if !matches!(panel.page, Page::Overview | Page::Indices) {
                            ui.label(RichText::new(title).strong().size(text::TITLE));
                        }
                        if panel.page != Page::Rest
                            && !(panel.page == Page::Indices && panel.status.starts_with("HTTP 2"))
                            && !panel.status.is_empty()
                        {
                            ui.label(RichText::new(&panel.status).color(pal().muted));
                            if panel.status.starts_with("HTTP 4")
                                || panel.status.starts_with("HTTP 5")
                            {
                                SectionHeader::new(t!("es.error_details")).fold(
                                    ui,
                                    "es_error_details",
                                    false,
                                    |ui| {
                                        ui.add(egui::Label::new(&panel.response).selectable(true));
                                    },
                                );
                            }
                        }
                        match panel.page {
                            Page::Settings => self.elastic_connection_ui(ui, ctx),
                            Page::Overview => self.elastic_overview_ui(ui, ctx),
                            Page::Indices => self.elastic_indices_ui(ui, ctx),
                            Page::Documents => self.elastic_documents_ui(ui, ctx),
                            Page::Queries => {}
                            Page::Analysis => self.elastic_analysis_ui(ui, ctx),
                            Page::Rest => self.elastic_rest_ui(ui, ctx),
                            Page::Diagnostics => self.elastic_diagnostics_ui(ui, ctx),
                        }
                    });
            });
    }

    /// The tabs of the pages: what was chosen anew, and the strip.
    fn elastic_navigation(&mut self, ui: &mut Ui) -> (Option<Page>, Option<Strip>) {
        let mut tab = None;
        let client = self.elastic_host.client();
        let status = self.elastic_host.status();
        let panel = &mut self.elastic_workspace;
        let nav = Frame::new().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let page = panel.page;
            let running = matches!(status, neruvik_plugin_host::Status::Running { .. });
            let picked_tab = &mut panel.picked_tab;
            if !running {
                *picked_tab = None;
            }
            let action = panel.navigation.show_with(
                ui,
                &client,
                &status,
                panel.job.is_some(),
                |_, ui, view, ready| {
                    let (event, selected) =
                        navigation_event(ui, view, page, (running, ready), picked_tab);
                    tab = selected;
                    event
                },
            );
            if let Some(PluginAction::OpenElasticsearchPage { page: picked }) = action {
                return (picked != page).then_some(picked);
            }
            // Connection settings stay reachable when the worker cannot mount a view.
            if matches!(
                status,
                neruvik_plugin_host::Status::Failed(_) | neruvik_plugin_host::Status::Stopped
            ) && page != Page::Settings
                && ui
                    .add(ActionButton::quiet(t!("es.nav.connection")).toolbar())
                    .clicked()
            {
                return Some(Page::Settings);
            }
            None
        });
        (nav.inner, tab)
    }

    fn select_elastic_page(&mut self, page: Page, ctx: &Context) {
        let client = self.elastic_host.client();
        let panel = &mut self.elastic_workspace;
        match panel.page {
            Page::Overview => panel.overview_view.close(client),
            Page::Indices => panel.indices_view.close(client),
            Page::Analysis => panel.analysis_view.close(client),
            Page::Rest => panel.rest.close(client),
            Page::Diagnostics => panel.diagnostics_view.close(client),
            _ => {}
        }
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
            Page::Indices => panel.reload_indices = true,
            Page::Queries => panel.queries.reload_saved(),
            _ => {}
        }
        ctx.request_repaint();
    }

    fn start_elastic_dashboard(&mut self, ctx: &Context) {
        if !self.elastic_available() {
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
        let client = self.elastic_host.client();
        let status = self.elastic_host.status();
        let action = panel.overview_view.show_regions(
            ui,
            &client,
            &status,
            panel.job.is_some(),
            |ui, source, region| panel.dashboard.show_region(ui, config, source, region),
        );
        panel.dashboard.repaint_after(ctx);
        self.apply_workspace_action(ctx, action);
    }

    fn apply_workspace_action(&mut self, ctx: &Context, action: Option<PluginAction>) {
        match action {
            Some(PluginAction::OpenElasticsearchPage { page }) => {
                self.select_elastic_page(page, ctx);
            }
            Some(PluginAction::ElasticsearchWorkspace { action }) => match action {
                WorkspaceAction::RefreshOverview => self.start_elastic_dashboard(ctx),
                WorkspaceAction::SelectIndex { name } if concrete_index(&name) => {
                    self.select_elastic_page(Page::Indices, ctx);
                    self.elastic_workspace.indices.select_from_dashboard(name);
                }
                WorkspaceAction::ShowDocuments => {
                    self.select_elastic_page(Page::Documents, ctx);
                    self.run_elastic_search(ctx, 0);
                }
                WorkspaceAction::LoadIndices {
                    request,
                    metadata,
                    health,
                } => {
                    self.elastic_workspace.pending = None;
                    self.request_elastic_workspace(
                        ctx,
                        reqwest::Method::GET,
                        request.path,
                        request.body,
                        "indices",
                        indices::Followup::List { metadata, health },
                    );
                }
                WorkspaceAction::InspectIndex {
                    name,
                    request,
                    shards,
                } if concrete_index(&name) => {
                    self.elastic_workspace.prepare_index_detail(name);
                    self.request_elastic_workspace(
                        ctx,
                        reqwest::Method::GET,
                        request.path,
                        request.body,
                        "index-detail",
                        indices::Followup::Shards(shards),
                    );
                }
                WorkspaceAction::ManageIndex { name } => {
                    self.elastic_workspace.open_index_operations(&name);
                }
                WorkspaceAction::ChangeIndex { request } => {
                    self.run_workspace_request(ctx, request, "index-action");
                }
                WorkspaceAction::Profile { request } => {
                    self.run_workspace_request(ctx, request, "profile");
                }
                WorkspaceAction::Explain { request } => {
                    self.elastic_workspace.analysis.clear_explanation();
                    self.run_workspace_request(ctx, request, "explain");
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn run_workspace_request(
        &mut self,
        ctx: &Context,
        request: WorkspaceRequest,
        mode: &'static str,
    ) {
        let Ok(method) = request.method.parse() else {
            self.elastic_workspace.status =
                elasticsearch::plugin_error(neruvik_plugin_host::Error::Incompatible);
            return;
        };
        if mode == "profile" {
            self.run_elastic_query(ctx, (method, request.path, request.body, mode));
        } else {
            self.elastic_workspace_request(ctx, method, request.path, request.body, mode);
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
                    Message::warning(reason).show(ui);
                }
                show_data(ui, &panel.data);
            });
        }
    }

    pub(super) fn close_elastic_views(&mut self) {
        let client = self.elastic_host.client();
        self.elastic_workspace.navigation.close(client.clone());
        self.elastic_workspace.rest.close(client.clone());
        self.elastic_workspace
            .diagnostics_view
            .close(client.clone());
        self.elastic_workspace.overview_view.close(client.clone());
        self.elastic_workspace.indices_view.close(client.clone());
        self.elastic_workspace.analysis_view.close(client);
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

/// Draw the tabs. A request may start while a tab is being clicked, so the tabs stay enabled
/// while the worker is `running`, and the picked one waits until the worker is `ready`.
fn navigation_event(
    ui: &mut Ui,
    view: &View,
    page: Page,
    (running, ready): (bool, bool),
    picked: &mut Option<String>,
) -> (Option<Event>, Option<Strip>) {
    let active = if page == Page::Diagnostics {
        Page::Overview
    } else {
        page
    };
    let controls = view.sections.iter().flat_map(|section| &section.controls);
    let tabs = controls.filter_map(|control| match &control.kind {
        ControlKind::Button { label } => Some((control.id.as_str(), label)),
        _ => None,
    });
    let mut chosen = active.id();
    let strip = TabStrip::new("Elasticsearch", tabs)
        .inset(8.0)
        .room(ENVIRONMENT + 16.0);
    let shown = ui
        .add_enabled_ui(running, |ui| strip.show(ui, &mut chosen))
        .inner;
    // Diagnostics are below the overview, which takes the person back to it.
    if shown.pressed {
        *picked = Some(chosen.to_owned());
    }
    let action = picked.take_if(|_| ready);
    let event = action.map(|action| Event {
        view: view.id.clone(),
        revision: view.revision,
        action,
        fields: std::collections::BTreeMap::new(),
    });
    (event, Some((shown.selected, shown.rest)))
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

/// A request to the cluster: method, path, body, and what to do with the response.
type Call = (reqwest::Method, String, String, &'static str);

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
        assert_eq!(app.tools, [] as [tools::Tool; 0]);
        app.elastic_fixture = true;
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
    fn a_tab_clicked_as_a_request_starts_opens_after_it() {
        use egui_kittest::kittest::Queryable as _;
        let view = View {
            id: "navigation".into(),
            revision: 1,
            sections: vec![neruvik_plugin_api::ui::Section {
                id: "tabs".into(),
                title: String::new(),
                controls: vec![neruvik_plugin_api::ui::Control {
                    id: "analysis".into(),
                    kind: ControlKind::Button {
                        label: "Query analysis".into(),
                    },
                }],
            }],
            outputs: Vec::new(),
            set: std::collections::BTreeMap::new(),
        };
        // Whether the worker is ready, the tab that waits, and the action that was sent.
        let state = (true, None, None::<String>);
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, (ready, picked, sent): &mut (bool, Option<String>, Option<String>)| {
                if let (Some(event), _) =
                    navigation_event(ui, &view, Page::Indices, (true, *ready), picked)
                {
                    *sent = Some(event.action);
                }
            },
            state,
        );
        let at = harness.get_by_label("Query analysis").rect().center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        harness.event(egui::Event::PointerMoved(at));
        harness.event(button(true));
        harness.step();
        harness.state_mut().0 = false;
        harness.event(button(false));
        harness.step();
        assert_eq!(harness.state().2, None, "the request is still running");
        harness.state_mut().0 = true;
        harness.step();
        assert_eq!(harness.state().2.as_deref(), Some("analysis"));
    }
}
