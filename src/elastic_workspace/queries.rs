use super::{
    card, copyable_text, field, primary, rest, section_title, table, valid_search_target, App,
    Call, Page,
};
use crate::{elasticsearch, pal};
use egui::{Context, RichText, Ui};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::path::Path;

const MATCH_ALL: &str = r#"{
  "query": { "match_all": {} }
}"#;
const TEMPLATES: [(&str, &str); 4] = [
    ("es.queries.match_all", MATCH_ALL),
    (
        "es.queries.match",
        r#"{"query":{"match":{"title":"Elasticsearch"}}}"#,
    ),
    (
        "es.queries.filter",
        r#"{"query":{"bool":{"filter":[{"term":{"status":"published"}}]}}}"#,
    ),
    (
        "es.queries.aggregation",
        r#"{"size":0,"aggs":{"by_status":{"terms":{"field":"status.keyword"}}}}"#,
    ),
];

#[derive(Clone, Copy, Default, PartialEq)]
enum ResultTab {
    #[default]
    Hits,
    Json,
    Curl,
    Shards,
    Time,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Library {
    #[default]
    Saved,
    Templates,
    History,
}

struct Draft {
    target: String,
    body: String,
    method: reqwest::Method,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            target: "*".into(),
            body: MATCH_ALL.into(),
            method: reqwest::Method::POST,
        }
    }
}

impl Draft {
    fn request(&self, run: Run) -> Result<Call, String> {
        let target = self.target.trim();
        if !valid_search_target(target) {
            return Err(t!("es.error.search_target").into_owned());
        }
        let mut body: Map<String, Value> = if self.body.trim().is_empty() {
            Map::new()
        } else {
            serde_json::from_str(&self.body)
                .map_err(|error| t!("es.error.query_dsl", error = error).into_owned())?
        };
        let mode = match run {
            Run::Search => "query",
            Run::Profile => {
                body.insert("profile".into(), Value::Bool(true));
                "profile"
            }
        };
        Ok((
            self.method.clone(),
            format!("/{target}/_search"),
            pretty(&Value::Object(body)),
            mode,
        ))
    }

    fn from_request(request: &str) -> Option<Self> {
        let (method, path, body) = elasticsearch::parse_query(request).ok()?;
        if !matches!(method, reqwest::Method::GET | reqwest::Method::POST) {
            return None;
        }
        let target = if path == "/_search" {
            "*"
        } else {
            path.strip_prefix('/')?.strip_suffix("/_search")?
        };
        if !valid_search_target(target) {
            return None;
        }
        Some(Self {
            target: target.into(),
            body,
            method,
        })
    }
}

#[derive(Clone, Copy)]
enum Run {
    Search,
    Profile,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum HitOrder {
    #[default]
    Returned,
    Score,
    Id,
}

struct ResultControls {
    tab: ResultTab,
    order: HitOrder,
    shown: usize,
}

impl Default for ResultControls {
    fn default() -> Self {
        Self {
            tab: ResultTab::default(),
            order: HitOrder::default(),
            shown: 10,
        }
    }
}

pub(super) struct ResultView {
    pub(super) body: Value,
    pub(super) sent: Value,
    pub(super) target: String,
    pub(super) elapsed: u128,
    pub(super) raw: String,
    curl: String,
}

struct Editor {
    draft: Draft,
    result: Option<ResultView>,
    title: String,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            draft: Draft::default(),
            result: None,
            title: t!("es.queries.new").into_owned(),
        }
    }
}

pub(super) struct Workbench {
    editors: Vec<Editor>,
    active: usize,
    name: String,
    library: Library,
    results: ResultControls,
    history: VecDeque<String>,
    notice: String,
}

impl Default for Workbench {
    fn default() -> Self {
        Self {
            editors: vec![Editor::default()],
            active: 0,
            name: String::new(),
            library: Library::default(),
            results: ResultControls::default(),
            history: VecDeque::new(),
            notice: String::new(),
        }
    }
}

impl Workbench {
    pub(super) fn complete(&mut self, result: ResultView) {
        self.editors[self.active].result = Some(result);
    }

    fn show(&mut self, ui: &mut Ui, root: &Path, indices: &[&str]) -> Option<Run> {
        if ui.available_width() >= 760.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(210.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.library(ui, root);
                    },
                );
                ui.vertical(|ui| self.editor(ui, root, indices)).inner
            })
            .inner
        } else {
            self.library(ui, root);
            self.editor(ui, root, indices)
        }
    }

    fn editor(&mut self, ui: &mut Ui, root: &Path, indices: &[&str]) -> Option<Run> {
        self.tabs(ui);
        let editor = &mut self.editors[self.active];
        let run =
            card(ui, |ui| {
                let action = editor.draft.controls(ui, indices);
                ui.add(
                    crate::theme::textarea(&mut editor.draft.body)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(12)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.add(field(&mut self.name, &t!("es_rest.query_name"), 165.0));
                    if ui.button(t!("es_rest.save_es")).clicked() {
                        let result = editor.draft.request(Run::Search).and_then(
                            |(method, path, body, _)| {
                                rest::save_query(
                                    root,
                                    self.name.trim(),
                                    &format!("{method} {path}\n{body}"),
                                )
                            },
                        );
                        self.notice = result
                            .err()
                            .unwrap_or_else(|| t!("es_rest.saved").into_owned());
                        if self.notice == t!("es_rest.saved") {
                            editor.title = self.name.trim().to_owned();
                            self.library = Library::Saved;
                        }
                    }
                    ui.label(RichText::new(&self.notice).color(pal().muted));
                });
                action
            });
        if let Some(result) = &editor.result {
            result.show(ui, &mut self.results);
        }
        run
    }

    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (position, editor) in self.editors.iter().enumerate() {
                ui.selectable_value(&mut self.active, position, &editor.title);
            }
            if ui
                .add_enabled(self.editors.len() < 12, egui::Button::new("+"))
                .on_hover_text(t!("es.queries.new"))
                .clicked()
            {
                self.open(Editor::default());
            }
            if ui
                .add_enabled(self.editors.len() > 1, egui::Button::new("×"))
                .on_hover_text(t!("common.close"))
                .clicked()
            {
                self.editors.remove(self.active);
                self.active = self.active.min(self.editors.len() - 1);
            }
        });
    }

    fn open(&mut self, editor: Editor) {
        if self.editors.len() < 12 {
            self.active = self.editors.len();
            self.editors.push(editor);
        } else {
            self.notice = t!("es.queries.close_tab").into_owned();
        }
    }

    fn library(&mut self, ui: &mut Ui, root: &Path) {
        let picked = card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (tab, label) in [
                    (Library::Saved, t!("es_rest.saved_short")),
                    (Library::Templates, t!("es.queries.templates")),
                    (Library::History, t!("es_rest.history_short")),
                ] {
                    ui.selectable_value(&mut self.library, tab, label);
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("elastic-query-library")
                .max_height(380.0)
                .show(ui, |ui| match self.library {
                    Library::Saved => self.saved(ui, root),
                    Library::Templates => {
                        TEMPLATES
                            .iter()
                            .enumerate()
                            .fold(None, |chosen, (i, (key, body))| {
                                ui.push_id(i, |ui| {
                                    let label = t!(*key);
                                    if ui.button(label.as_ref()).clicked() {
                                        Some(Editor {
                                            title: label.into_owned(),
                                            draft: Draft {
                                                body: pretty(
                                                    &serde_json::from_str(body).unwrap_or_default(),
                                                ),
                                                ..Draft::default()
                                            },
                                            result: None,
                                        })
                                    } else {
                                        chosen
                                    }
                                })
                                .inner
                            })
                    }
                    Library::History => {
                        if self.history.is_empty() {
                            ui.label(t!("es_rest.no_history"));
                        }
                        let mut picked = None;
                        for (i, request) in self.history.iter().enumerate() {
                            let title = request.lines().next().unwrap_or_default();
                            if ui
                                .push_id(i, |ui| ui.add(egui::Button::new(title).truncate()))
                                .inner
                                .clicked()
                            {
                                picked = Draft::from_request(request).map(|draft| Editor {
                                    draft,
                                    title: title.into(),
                                    result: None,
                                });
                            }
                        }
                        picked
                    }
                })
                .inner
        });
        if let Some(editor) = picked {
            self.open(editor);
        }
    }

    fn saved(&mut self, ui: &mut Ui, root: &Path) -> Option<Editor> {
        let paths = rest::saved_queries(root);
        if paths.is_empty() {
            ui.label(t!("es_rest.no_saved"));
        }
        let path = paths.iter().find(|path| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            ui.add(egui::Button::new(name).truncate()).clicked()
        })?;
        match rest::read_query(path) {
            Ok(request) => {
                if let Some(draft) = Draft::from_request(&request) {
                    let title = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    return Some(Editor {
                        draft,
                        title,
                        result: None,
                    });
                }
                self.notice = t!("es.queries.search_only").into_owned();
            }
            Err(error) => self.notice = t!("es_rest.read_error", error = error).into_owned(),
        }
        None
    }
}

impl Draft {
    fn controls(&mut self, ui: &mut Ui, indices: &[&str]) -> Option<Run> {
        ui.horizontal_wrapped(|ui| {
            super::index_target(
                ui,
                "es-query-target",
                &mut self.target,
                indices.iter().copied(),
                185.0,
            );
            egui::ComboBox::from_id_salt("es-query-method")
                .selected_text(self.method.as_str())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.method, reqwest::Method::POST, "POST");
                    ui.selectable_value(&mut self.method, reqwest::Method::GET, "GET");
                });
            let run = primary(ui, &t!("es_rest.run")).clicked();
            let profile = ui.button(t!("es.queries.profile")).clicked();
            if profile {
                Some(Run::Profile)
            } else {
                run.then_some(Run::Search)
            }
        })
        .inner
    }
}

impl ResultView {
    pub(super) fn new(
        body: Value,
        request: &Call,
        elapsed: u128,
        raw: String,
        curl: String,
    ) -> Self {
        Self {
            body,
            sent: serde_json::from_str(&request.2).unwrap_or_default(),
            target: request
                .1
                .trim_matches('/')
                .trim_end_matches("/_search")
                .into(),
            elapsed,
            raw,
            curl,
        }
    }

    fn show(&self, ui: &mut Ui, controls: &mut ResultControls) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (value, label) in [
                    (ResultTab::Hits, t!("es.search.results")),
                    (ResultTab::Json, "JSON".into()),
                    (ResultTab::Curl, "cURL".into()),
                    (ResultTab::Shards, t!("es.indices.shards")),
                    (ResultTab::Time, t!("es.queries.time")),
                ] {
                    ui.selectable_value(&mut controls.tab, value, label);
                }
            });
            self.summary(ui);
            match controls.tab {
                ResultTab::Hits => hits_table(ui, &self.body, controls),
                ResultTab::Json => copyable_text(ui, "query-response", &self.raw),
                ResultTab::Curl => copyable_text(ui, "query-curl", &self.curl),
                ResultTab::Shards => super::show_data(ui, &self.body["_shards"]),
                ResultTab::Time => self.timing(ui),
            }
        });
    }

    pub(super) fn summary(&self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("took: {}", millis(self.body["took"].as_u64())));
            ui.label(format!("timed_out: {}", scalar(&self.body["timed_out"])));
            let total = &self.body["hits"]["total"];
            if let Some(count) = total.as_u64().or_else(|| total["value"].as_u64()) {
                let hits = crate::i18n::plural("es.search.hits", count);
                let prefix = if total["relation"] == "gte" {
                    "≥ "
                } else {
                    ""
                };
                ui.label(format!("{prefix}{hits}"));
            }
            let shards = &self.body["_shards"];
            ui.label(format!(
                "{}: {}/{}",
                t!("es.indices.shards"),
                scalar(&shards["successful"]),
                scalar(&shards["total"])
            ));
        });
    }

    fn timing(&self, ui: &mut Ui) {
        ui.label(t!(
            "es.queries.server_time",
            time = millis(self.body["took"].as_u64())
        ));
        ui.label(t!("es.queries.client_time", time = self.elapsed));
    }
}

fn hits_table(ui: &mut Ui, body: &Value, controls: &mut ResultControls) {
    let hits = hits(body);
    if hits.is_empty() {
        ui.label(t!("es.search.no_results"));
    } else {
        hit_controls(ui, controls, hits.len());
        let mut rows: Vec<_> = hits.iter().collect();
        match controls.order {
            HitOrder::Returned => {}
            HitOrder::Score => rows.sort_by(|first, second| {
                second["_score"]
                    .as_f64()
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&first["_score"].as_f64().unwrap_or(f64::NEG_INFINITY))
            }),
            HitOrder::Id => rows.sort_by_key(|hit| hit["_id"].as_str()),
        }
        let fields: Vec<_> = ["title", "category", "published_at"]
            .into_iter()
            .filter(|field| hits.iter().any(|hit| hit["_source"].get(field).is_some()))
            .collect();
        let has_highlights = hits.iter().any(|hit| hit["highlight"].is_object());
        let mut headers = vec!["#", "_score", "_id", "_index"];
        if fields.is_empty() {
            headers.push("_source");
        }
        headers.extend(&fields);
        if has_highlights {
            headers.push("highlight");
        }
        egui::ScrollArea::vertical()
            .id_salt("es-query-hits")
            .max_height(320.0)
            .show(ui, |ui| {
                table(ui, "es-query-hits-table", &headers, |ui| {
                    for (i, hit) in rows.into_iter().take(controls.shown).enumerate() {
                        ui.label((i + 1).to_string());
                        for key in ["_score", "_id", "_index"] {
                            super::table_value(ui, &scalar(&hit[key]));
                        }
                        if fields.is_empty() {
                            super::table_value(ui, &scalar(&hit["_source"]));
                        }
                        for field in &fields {
                            super::table_value(ui, &scalar(&hit["_source"][field]));
                        }
                        if has_highlights {
                            super::table_value(ui, &scalar(&hit["highlight"]));
                        }
                        ui.end_row();
                    }
                });
            });
    }
    if !body["aggregations"].is_null() {
        section_title(ui, &t!("es.queries.aggregation"));
        super::show_data(ui, &body["aggregations"]);
    }
}

fn hit_controls(ui: &mut Ui, controls: &mut ResultControls, count: usize) {
    fn label(order: HitOrder) -> std::borrow::Cow<'static, str> {
        match order {
            HitOrder::Returned => t!("es.queries.returned_order"),
            HitOrder::Score => "_score ↓".into(),
            HitOrder::Id => "_id ↑".into(),
        }
    }

    ui.horizontal_wrapped(|ui| {
        ui.label(t!(
            "es.queries.shown",
            count = count.min(controls.shown),
            total = count
        ));
        egui::ComboBox::from_id_salt("es-query-hit-sort")
            .selected_text(label(controls.order))
            .show_ui(ui, |ui| {
                for order in [HitOrder::Returned, HitOrder::Score, HitOrder::Id] {
                    ui.selectable_value(&mut controls.order, order, label(order));
                }
            });
        egui::ComboBox::from_id_salt("es-query-hit-limit")
            .selected_text(t!("es.search.page_size", count = controls.shown))
            .show_ui(ui, |ui| {
                for size in [5, 10, 25, 50, 100, count] {
                    if size > 0 {
                        ui.selectable_value(&mut controls.shown, size, size.to_string());
                    }
                }
            });
    });
}

pub(super) fn hits(body: &Value) -> &[Value] {
    body["hits"]["hits"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

pub(super) fn millis(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value} ms"))
}

pub(super) fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

impl App {
    pub(super) fn elastic_queries_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let panel = &mut self.elastic_workspace;
        let indices: Vec<_> = panel.dashboard.index_names().collect();
        let run = ui
            .add_enabled_ui(panel.job.is_none(), |ui| {
                panel.queries.show(ui, workspace.root(), &indices)
            })
            .inner;
        if let Some(run) = run {
            let draft = &panel.queries.editors[panel.queries.active].draft;
            match draft.request(run) {
                Ok(call) => {
                    panel.queries.notice.clear();
                    rest::record_history(
                        &mut panel.queries.history,
                        format!("{} {}\n{}", call.0, call.1, call.2),
                    );
                    if matches!(run, Run::Profile) {
                        self.select_elastic_page(Page::Analysis, ctx);
                        self.elastic_workspace.analysis.set_search(
                            call.1.trim_matches('/').trim_end_matches("/_search"),
                            &call.2,
                        );
                    }
                    self.run_elastic_query(ctx, call);
                }
                Err(error) => panel.queries.notice = error,
            }
        }
    }

    pub(super) fn run_elastic_query(&mut self, ctx: &Context, call: Call) {
        let panel = &mut self.elastic_workspace;
        panel.query_curl = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.elasticsearch.get(&panel.environment))
            .and_then(|config| elasticsearch::curl(config, &call.0, &call.1, &call.2).ok())
            .unwrap_or_default();
        panel.query_call = Some(call.clone());
        self.elastic_workspace_request(ctx, call.0, call.1, call.2, call.3);
        if self.elastic_workspace.job.is_none() {
            self.elastic_workspace.query_call = None;
        }
    }
}

pub(super) fn profile_call(target: &str, body: &str) -> Result<Call, String> {
    Draft {
        target: target.into(),
        body: body.into(),
        ..Draft::default()
    }
    .request(Run::Profile)
}

pub(super) fn query_clause(sent: &Value) -> Value {
    sent.get("query")
        .cloned()
        .unwrap_or_else(|| json!({"match_all": {}}))
}
