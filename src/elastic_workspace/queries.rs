mod completion;

use super::{
    App, Call, Page, card, copyable_text, field, layout, rest, section_title, valid_search_target,
};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, IconButton};
use crate::drop_down::DropDown;
use crate::empty_state::EmptyState;
use crate::message::Message;
use crate::table;
use crate::tabs::{self, Tab, TabStrip};
use crate::theme::control;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{
    elasticsearch, pal,
    ui::editor::{Highlight, Source, syntax_for},
};
use egui::{Context, FontId, Id, Rect, RichText, Ui, Vec2, pos2};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// What a tab of the queries shows.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    /// The query with this ID.
    Query(usize),
    Response,
}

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
    selected: Option<usize>,
}

impl Default for ResultControls {
    fn default() -> Self {
        Self {
            tab: ResultTab::default(),
            order: HitOrder::default(),
            shown: 10,
            selected: None,
        }
    }
}

pub(super) struct ResultView {
    pub(super) body: Value,
    pub(super) sent: Value,
    pub(super) target: String,
    pub(super) elapsed: u128,
    pub(super) raw: Rc<str>,
    curl: String,
}

struct Editor {
    draft: Draft,
    file: Option<PathBuf>,
    result: Option<ResultView>,
    error: Option<String>,
    title: String,
    highlight: Highlight,
    id: usize,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            draft: Draft::default(),
            file: None,
            result: None,
            error: None,
            title: t!("es.queries.new").into_owned(),
            highlight: Highlight::default(),
            id: 0,
        }
    }
}

/// Retain the exact response independently of subsequent runs and closed queries.
struct ResponseTab {
    title: String,
    raw: Rc<str>,
    active: bool,
}

pub(super) struct Workbench {
    mapping: completion::Mapping,
    response: Option<ResponseTab>,
    editors: Vec<Editor>,
    active: usize,
    name: String,
    library: Library,
    results: ResultControls,
    history: VecDeque<String>,
    notice: String,
    next_id: usize,
    saved_paths: Option<Vec<PathBuf>>,
}

impl Default for Workbench {
    fn default() -> Self {
        Self {
            mapping: completion::Mapping::default(),
            response: None,
            editors: vec![Editor::default()],
            active: 0,
            name: String::new(),
            library: Library::default(),
            results: ResultControls::default(),
            history: VecDeque::new(),
            notice: String::new(),
            next_id: 1,
            saved_paths: None,
        }
    }
}

impl Workbench {
    pub(super) fn remember_mapping(&mut self, index: &str, mapping: &Value) {
        self.mapping = completion::Mapping::new(index, mapping);
    }

    pub(super) fn fail(&mut self, message: String) {
        let editor = &mut self.editors[self.active];
        editor.result = None;
        editor.error = Some(message);
    }

    pub(super) fn complete(&mut self, result: ResultView) {
        self.results.selected = None;
        self.editors[self.active].error = None;
        self.editors[self.active].result = Some(result);
    }

    pub(super) fn reload_saved(&mut self) {
        self.saved_paths = None;
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        indices: &[&str],
        source: &Source<'_>,
    ) -> Option<Run> {
        let selected = self.tabs(ui);
        tabs::panel(ui, selected, |ui| self.shown(ui, root, indices, source))
    }

    /// What the selected tab shows.
    fn shown(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        indices: &[&str],
        source: &Source<'_>,
    ) -> Option<Run> {
        if let Some(response) = &self.response
            && response.active
        {
            card(ui, |ui| {
                ui.heading(&response.title);
                copyable_text(ui, "response-tab", &response.raw);
            });
            return None;
        }
        let width = ui.available_width();
        let run = if width >= 920.0 {
            let utility = (width * 0.222).clamp(185.0, 265.0);
            let main = width - utility - ui.spacing().item_spacing.x;
            ui.horizontal_top(|ui| {
                let run = layout::column(ui, main, |ui| self.main(ui, root, indices, source));
                layout::column(ui, utility, |ui| self.utility(ui));
                run
            })
            .inner
        } else {
            self.main(ui, root, indices, source)
        };
        if let Some(error) = &self.editors[self.active].error {
            Message::error(error).show(ui);
        }
        if let Some(result) = &self.editors[self.active].result
            && result.show(ui, &mut self.results)
        {
            self.response = Some(ResponseTab {
                title: t!("es.queries.response", target = result.target).into_owned(),
                raw: Rc::clone(&result.raw),
                active: true,
            });
            ui.scroll_to_rect(
                egui::Rect::from_min_size(ui.min_rect().min, egui::Vec2::ZERO),
                Some(egui::Align::Min),
            );
        }
        run
    }

    fn main(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        indices: &[&str],
        source: &Source<'_>,
    ) -> Option<Run> {
        let width = ui.available_width();
        if width >= 660.0 {
            let library = (width * 0.235).clamp(145.0, 215.0);
            let editor = width - library - ui.spacing().item_spacing.x;
            ui.horizontal_top(|ui| {
                layout::column(ui, library, |ui| {
                    card(ui, |ui| {
                        ui.set_min_height(276.0);
                        self.library(ui, root)
                    })
                });
                layout::column(ui, editor, |ui| self.editor(ui, root, indices, source))
            })
            .inner
        } else {
            ActionButton::secondary(t!("es_rest.library"))
                .toolbar()
                .form(ui, |ui| {
                    ui.set_width(218.0);
                    if self.library(ui, root) {
                        ui.close();
                    }
                });
            self.editor(ui, root, indices, source)
        }
    }

    fn editor(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        indices: &[&str],
        source: &Source<'_>,
    ) -> Option<Run> {
        let run = card(ui, |ui| {
            let action = self.controls(ui, indices, root);
            let editor = &mut self.editors[self.active];
            if let Some(file) = &editor.file {
                ui.label(RichText::new(file.display().to_string()).color(pal().muted));
            }
            let edit = editor.text_edit(ui, source);
            completion::show(
                ui,
                edit,
                &mut editor.draft.body,
                self.mapping.fields(&editor.draft.target),
            );
            action
        });
        if !self.notice.is_empty() {
            ui.label(RichText::new(&self.notice).color(pal().muted));
        }
        run
    }

    fn controls(&mut self, ui: &mut Ui, indices: &[&str], root: &Path) -> Option<Run> {
        ui.horizontal_wrapped(|ui| {
            self.editors[self.active].draft.target_controls(ui, indices);
            let run = ui
                .add(ActionButton::primary(t!("es_rest.run")).toolbar())
                .clicked();
            let profile = ui
                .add(ActionButton::secondary(t!("es.queries.profile")).toolbar())
                .clicked();
            ActionButton::secondary(t!("common.save"))
                .toolbar()
                .form(ui, |ui| {
                    if self.save(ui, root) {
                        ui.close();
                    }
                });
            if ui
                .add(ActionButton::secondary(t!("query_file.open")).toolbar())
                .clicked()
                && let Some(file) = crate::query_files::pick(ui.ctx(), root, "es", false)
                && let Some(editor) = self.read_editor(&file)
            {
                self.notice.clear();
                self.open(editor);
            }
            if profile {
                Some(Run::Profile)
            } else {
                run.then_some(Run::Search)
            }
        })
        .inner
    }

    fn save(&mut self, ui: &mut Ui, root: &Path) -> bool {
        let save_as = ui
            .add(ActionButton::secondary(t!("query_file.save_as")).toolbar())
            .clicked();
        ui.separator();
        ui.label(t!("es_rest.query_name"));
        ui.add(field(&mut self.name, "", 160.0));
        if !save_as
            && !ui
                .add(ActionButton::secondary(t!("es_rest.save_es")).toolbar())
                .clicked()
        {
            return false;
        }
        let editor = &mut self.editors[self.active];
        let result = editor
            .draft
            .request(Run::Search)
            .and_then(|(method, path, body, _)| {
                let query = format!("{method} {path}\n{body}");
                if save_as {
                    rest::save_as(ui, root, &query)
                } else {
                    rest::save_query(root, self.name.trim(), &query).map(Some)
                }
            });
        match result {
            Ok(Some(file)) => {
                editor.title = file
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                editor.file = Some(file);
                if !save_as {
                    self.name.clear();
                    self.library = Library::Saved;
                }
                self.reload_saved();
                self.notice = t!("es_rest.saved").into_owned();
            }
            Ok(None) => {}
            Err(error) => self.notice = error,
        }
        true
    }

    /// The tabs of the open queries, and of a response that was opened in one. Gives the
    /// selected tab.
    fn tabs(&mut self, ui: &mut Ui) -> Id {
        let one = self.editors.len() == 1;
        let tabs = self.editors.iter().map(|editor| {
            let tab = Tab::new(Open::Query(editor.id), editor.title.clone()).about(editor.id);
            if one {
                tab
            } else {
                tab.closable(t!("tabs.close", name = editor.title))
            }
        });
        let response = self.response.as_ref().map(|response| {
            Tab::new(Open::Response, response.title.clone())
                .about("response")
                .closable(t!("tabs.close", name = response.title))
        });
        let mut open = match &self.response {
            Some(response) if response.active => Open::Response,
            _ => Open::Query(self.editors[self.active].id),
        };
        let strip = TabStrip::new(t!("es.queries.tabs"), tabs.chain(response))
            .room(control::TOOLBAR + 4.0)
            .show(ui, &mut open);
        if strip.changed {
            if let Some(response) = &mut self.response {
                response.active = open == Open::Response;
            }
            if let Some(position) = self.position(open) {
                self.results.selected = None;
                self.active = position;
            }
        }
        match strip.closed {
            Some(Open::Response) => self.response = None,
            Some(closed) => {
                if let Some(position) = self.position(closed) {
                    self.close(position);
                }
            }
            None => {}
        }
        let left = strip.rest.left() + 4.0 + control::TOOLBAR / 2.0;
        let place = Rect::from_center_size(
            pos2(left, strip.rest.center().y),
            Vec2::splat(control::TOOLBAR),
        );
        let id = ui.scope_id().with("add-query");
        let add = IconButton::new(MenuIcon::Plus, t!("es.queries.add"));
        let add = add.enabled(self.editors.len() < 12);
        if add.show_at(ui, id, place).clicked() {
            self.open(Editor::default());
        }
        strip.selected
    }

    fn position(&self, open: Open) -> Option<usize> {
        let is = |editor: &Editor| open == Open::Query(editor.id);
        self.editors.iter().position(is)
    }

    fn close(&mut self, position: usize) {
        self.results.selected = None;
        self.editors.remove(position);
        if position < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.editors.len() - 1);
    }

    fn open(&mut self, mut editor: Editor) {
        if self.editors.len() < 12 {
            if let Some(tab) = &mut self.response {
                tab.active = false;
            }
            self.active = self.editors.len();
            editor.id = self.next_id;
            self.next_id += 1;
            self.editors.push(editor);
        } else {
            self.notice = t!("es.queries.close_tab").into_owned();
        }
    }

    fn library(&mut self, ui: &mut Ui, root: &Path) -> bool {
        let tabs = [
            (Library::Saved, t!("es_rest.saved_short")),
            (Library::Templates, t!("es.queries.templates")),
            (Library::History, t!("es_rest.history_short")),
        ];
        let tab = TabStrip::new(t!("es.library"), tabs).show(ui, &mut self.library);
        let picked = tabs::panel(ui, tab.selected, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("elastic-query-library")
                .max_height(225.0)
                .show(ui, |ui| match self.library {
                    Library::Saved => self.saved(ui, root),
                    Library::Templates => templates(ui),
                    Library::History => history(ui, &self.history, self.history.len()),
                })
                .inner
        });
        if let Some(editor) = picked {
            self.open(editor);
            true
        } else {
            false
        }
    }

    fn utility(&mut self, ui: &mut Ui) {
        let picked = card(ui, |ui| {
            ui.label(RichText::new(t!("es_rest.history")).strong());
            history(ui, &self.history, 5)
        });
        let template = card(ui, |ui| {
            ui.label(RichText::new(t!("es.queries.quick_templates")).strong());
            templates(ui)
        });
        if let Some(editor) = picked.or(template) {
            self.open(editor);
        }
    }

    fn saved(&mut self, ui: &mut Ui, root: &Path) -> Option<Editor> {
        let paths = self.saved_paths.get_or_insert_with(|| {
            rest::saved_queries(root)
                .into_iter()
                .filter(|path| {
                    rest::read_query(path)
                        .ok()
                        .and_then(|request| Draft::from_request(&request))
                        .is_some()
                })
                .collect()
        });
        if paths.is_empty() {
            ui.label(RichText::new(t!("es_rest.no_saved")).color(pal().muted));
        }
        let path = paths.iter().find(|path| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            layout::list_item(ui, &name, false).clicked()
        })?;
        let file = path.clone();
        self.read_editor(&file)
    }

    fn read_editor(&mut self, path: &Path) -> Option<Editor> {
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
                        file: Some(path.to_owned()),
                        title,
                        ..Editor::default()
                    });
                }
                self.notice = t!("es.queries.search_only").into_owned();
                self.reload_saved();
            }
            Err(error) => {
                self.notice = t!("es_rest.read_error", error = error).into_owned();
                self.reload_saved();
            }
        }
        None
    }
}

fn templates(ui: &mut Ui) -> Option<Editor> {
    let mut picked = None;
    for (key, body) in TEMPLATES {
        let title = t!(key);
        if layout::list_item(ui, &title, false).clicked() {
            picked = Some(Editor {
                title: title.into_owned(),
                draft: Draft {
                    body: pretty(&serde_json::from_str(body).unwrap_or_default()),
                    ..Draft::default()
                },
                ..Editor::default()
            });
        }
    }
    picked
}

fn history(ui: &mut Ui, history: &VecDeque<String>, limit: usize) -> Option<Editor> {
    if history.is_empty() {
        ui.label(RichText::new(t!("es_rest.no_history")).color(pal().muted));
    }
    let mut picked = None;
    for (i, request) in history.iter().take(limit).enumerate() {
        let title = request.lines().next().unwrap_or_default();
        if ui
            .push_id(i, |ui| layout::list_item(ui, title, false))
            .inner
            .clicked()
        {
            picked = Draft::from_request(request).map(|draft| Editor {
                draft,
                title: title.into(),
                ..Editor::default()
            });
        }
    }
    picked
}

impl Editor {
    fn text_edit(&mut self, ui: &mut Ui, source: &Source<'_>) -> egui::text_edit::TextEditOutput {
        egui::Frame::new()
            .fill(pal().base)
            .stroke(egui::Stroke::new(1.0_f32, pal().line))
            .corner_radius(5)
            .inner_margin(egui::Margin::symmetric(7, 5))
            .show(ui, |ui| {
                let height = source.row_height
                    * if ui.available_width() < 420.0 {
                        10.0
                    } else {
                        13.0
                    };
                let width = ui.available_width();
                egui::ScrollArea::both()
                    .id_salt(("es-query-editor", self.id))
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_height(height);
                        ui.horizontal_top(|ui| {
                            let line_count = self
                                .draft
                                .body
                                .bytes()
                                .filter(|byte| *byte == b'\n')
                                .count()
                                + 1;
                            let numbers = (1..=line_count)
                                .map(|line| format!("{line:>3}"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.add(
                                egui::Label::new(
                                    RichText::new(numbers)
                                        .font(source.font.clone())
                                        .color(pal().muted),
                                )
                                .extend()
                                .selectable(false),
                            );
                            let highlight = &mut self.highlight;
                            let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                                highlight.galley(ui, text.as_str(), source)
                            };
                            #[expect(
                                clippy::disallowed_methods,
                                reason = "an editor of code with colors and completion"
                            )]
                            let edit = egui::TextEdit::multiline(&mut self.draft.body)
                                .hint_text("Query DSL")
                                .id_salt(self.id)
                                .font(source.font.clone())
                                .frame(egui::Frame::NONE)
                                .desired_rows(1)
                                .desired_width((width - 37.0).max(0.0))
                                .min_size(egui::vec2(0.0, height))
                                .layouter(&mut layouter);
                            edit.show(ui)
                        })
                        .inner
                    })
                    .inner
            })
            .inner
    }
}

impl Draft {
    fn target_controls(&mut self, ui: &mut Ui, indices: &[&str]) {
        let width = (ui.available_width() * 0.36).clamp(85.0, 175.0);
        ui.label(RichText::new(t!("es.indices.col_index")).color(pal().muted));
        super::index_target(ui, &mut self.target, indices.iter().copied(), width);
        let methods = [reqwest::Method::POST, reqwest::Method::GET];
        let methods = methods.map(|method| (method.clone(), method.to_string()));
        DropDown::new(t!("es.queries.method"), methods).show(ui, &mut self.method);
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
            raw: raw.into(),
            curl,
        }
    }

    fn show(&self, ui: &mut Ui, controls: &mut ResultControls) -> bool {
        let mut open = false;
        card(ui, |ui| {
            self.result_summary(ui);
            let tabs = [
                (ResultTab::Hits, t!("es.search.results")),
                (ResultTab::Json, "JSON".into()),
                (ResultTab::Curl, "cURL".into()),
                (ResultTab::Shards, t!("es.indices.shards")),
                (ResultTab::Time, t!("es.queries.time")),
            ];
            let tab = TabStrip::new(t!("es_rest.response"), tabs).show(ui, &mut controls.tab);
            tabs::panel(ui, tab.selected, |ui| match controls.tab {
                ResultTab::Hits => hits_table(ui, &self.body, controls),
                ResultTab::Json => {
                    open = ui
                        .add(ActionButton::secondary(t!("es.queries.open_response")).toolbar())
                        .clicked();
                    copyable_text(ui, "query-response", &self.raw);
                }
                ResultTab::Curl => copyable_text(ui, "query-curl", &self.curl),
                ResultTab::Shards => super::show_data(ui, &self.body["_shards"]),
                ResultTab::Time => self.timing(ui),
            });
        });
        open
    }

    fn result_summary(&self, ui: &mut Ui) {
        let timed_out = self.body["timed_out"].as_bool();
        let failed = self.body["_shards"]["failed"].as_u64();
        ui.horizontal_wrapped(|ui| {
            if timed_out == Some(true) || failed.is_some_and(|count| count > 0) {
                ui.add(Badge::new(t!("es.queries.partial"), Tone::Warning));
                if timed_out == Some(true) {
                    ui.colored_label(pal().amber, t!("es.queries.timeout"));
                }
                if let Some(count) = failed.filter(|n| *n > 0) {
                    ui.colored_label(pal().amber, t!("es.queries.failed", count = count));
                }
            } else if timed_out == Some(false) && failed == Some(0) {
                ui.add(Badge::new(t!("es.queries.complete"), Tone::Success));
            }
            ui.strong(&self.target);
            self.summary(ui);
        });
    }

    pub(super) fn summary(&self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!(
                "es.queries.server_time",
                time = millis(self.body["took"].as_u64())
            ));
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
        let total = &body["hits"]["total"];
        let none = total == 0 || (total["value"] == 0 && total["relation"] != "gte");
        let title = if none {
            t!("es.queries.no_matches")
        } else {
            t!("es.search.no_results")
        };
        EmptyState::new(MenuIcon::Search, title).inline().show(ui);
    } else {
        hit_controls(ui, controls, hits.len());
        let mut rows: Vec<_> = hits.iter().enumerate().collect();
        match controls.order {
            HitOrder::Returned => {}
            HitOrder::Score => rows.sort_by(|(_, first), (_, second)| {
                second["_score"]
                    .as_f64()
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&first["_score"].as_f64().unwrap_or(f64::NEG_INFINITY))
            }),
            HitOrder::Id => rows.sort_by_key(|(_, hit)| hit["_id"].as_str()),
        }
        let fields: Vec<_> = ["title", "category", "published_at"]
            .into_iter()
            .filter(|field| hits.iter().any(|hit| hit["_source"].get(field).is_some()))
            .collect();
        let has_highlights = hits.iter().any(|hit| hit["highlight"].is_object());
        let mut columns = vec![
            layout::TableColumn::new("#", 26.0, 0.0).numbers(),
            layout::TableColumn::new("_score", 62.0, 0.0).numbers(),
            layout::TableColumn::new("_id", 65.0, 0.5),
            layout::TableColumn::new("_index", 90.0, 1.0),
        ];
        for field in &fields {
            let (width, weight) = match *field {
                "title" => (128.0, 4.0),
                "category" => (80.0, 1.0),
                _ => (78.0, 1.0),
            };
            columns.push(layout::TableColumn::new(*field, width, weight));
        }
        if fields.is_empty() {
            columns.push(layout::TableColumn::new("_source", 148.0, 4.0));
        }
        if has_highlights {
            columns.push(layout::TableColumn::new("highlight", 120.0, 3.0));
        }
        let shown = rows.len().min(controls.shown);
        let (ctx, id) = (ui.ctx().clone(), ui.scope_id().with("es-query-hits"));
        layout::grid(ui, "es-query-hits", &columns, shown.min(8), |body| {
            body.rows(layout::ROW_HEIGHT, shown, |mut row| {
                let i = row.index();
                let (index, hit) = rows[i];
                let selected = controls.selected == Some(index);
                let chosen = table::pick(&ctx, id, selected, &mut row, |row| {
                    row.col(|ui| {
                        table::number(ui, (i + 1).to_string());
                    });
                    row.col(|ui| {
                        table::number(ui, scalar(&hit["_score"]));
                    });
                    let title = table::name(row, &scalar(&hit["_id"]), selected, true)
                        .on_hover_text(t!("es.queries.inspect"));
                    row.col(|ui| hit_cell(ui, &hit["_index"]));
                    if fields.is_empty() {
                        row.col(|ui| hit_cell(ui, &hit["_source"]));
                    }
                    for field in &fields {
                        row.col(|ui| hit_cell(ui, &hit["_source"][field]));
                    }
                    if has_highlights {
                        row.col(|ui| highlight_cell(ui, &hit["highlight"]));
                    }
                    title
                });
                if chosen {
                    controls.selected = (!selected).then_some(index);
                }
            });
        });
    }
    if let Some(hit) = controls.selected.and_then(|i| hits.get(i)) {
        ui.strong(format!(
            "{} / {}",
            scalar(&hit["_index"]),
            scalar(&hit["_id"])
        ));
        ui.push_id("selected-hit", |ui| super::show_data(ui, hit));
    }
    if !body["aggregations"].is_null() {
        section_title(ui, &t!("es.queries.aggregation"));
        super::show_data(ui, &body["aggregations"]);
    }
}

fn hit_cell(ui: &mut Ui, value: &Value) {
    let text = scalar(value);
    ui.add(egui::Label::new(&text).truncate())
        .on_hover_text(text);
}

fn highlight_cell(ui: &mut Ui, highlight: &Value) {
    let snippet = highlight
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(_, fragments)| {
            fragments
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .next();
    if let Some(snippet) = snippet {
        let snippet = snippet.replace("<em>", "").replace("</em>", "");
        ui.add(egui::Label::new(RichText::new(&snippet).color(pal().amber)).truncate())
            .on_hover_text(snippet);
    } else {
        layout::cell(ui, "—");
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
        let orders = [HitOrder::Returned, HitOrder::Score, HitOrder::Id];
        let orders = orders.map(|order| (order, label(order)));
        DropDown::new(t!("es.queries.order"), orders).show(ui, &mut controls.order);
        let sizes = [5, 10, 25, 50, 100, count];
        let sizes = sizes.into_iter().filter(|size| *size > 0);
        let shown = t!("es.search.page_size", count = controls.shown);
        DropDown::new(
            t!("es.queries.limit"),
            sizes.map(|size| (size, size.to_string())),
        )
        .shown(shown)
        .show(ui, &mut controls.shown);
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
        let font = FontId::monospace(text::SMALL);
        let source = Source {
            syntax: syntax_for(&self.syntax, Path::new("query.json")),
            syntax_set: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: ui.fonts_mut(|fonts| fonts.row_height(&font)),
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let panel = &mut self.elastic_workspace;
        let indices: Vec<_> = panel.dashboard.index_names().collect();
        let run = ui
            .add_enabled_ui(panel.job.is_none(), |ui| {
                panel.queries.show(ui, workspace.root(), &indices, &source)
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
                        self.elastic_workspace.analysis.queue_profile(
                            call.1.trim_matches('/').trim_end_matches("/_search"),
                            &call.2,
                            call.0,
                        );
                    } else {
                        self.run_elastic_query(ctx, call);
                    }
                }
                Err(error) => panel.queries.fail(error),
            }
        }
    }

    pub(super) fn run_elastic_query(&mut self, ctx: &Context, call: Call) {
        let panel = &mut self.elastic_workspace;
        if call.3 == "query" {
            let editor = &mut panel.queries.editors[panel.queries.active];
            editor.result = None;
            editor.error = None;
        }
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

pub(super) fn query_clause(sent: &Value) -> Value {
    sent.get("query")
        .cloned()
        .unwrap_or_else(|| json!({"match_all": {}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_files_round_trip_outside_the_library() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("my search.es");
        let body = r#"{"query":{"match_all":{}}}"#;
        let query = format!("POST /products/_search\n{body}");
        crate::query_files::create(&file, "es", query.as_bytes())?;
        let mut bench = Workbench::default();
        let editor = bench.read_editor(&file).expect("search request");
        assert_eq!(editor.file.as_deref(), Some(file.as_path()));
        assert_eq!(editor.title, "my search");
        assert_eq!(editor.draft.target, "products");
        assert_eq!(editor.draft.method, reqwest::Method::POST);
        assert_eq!(editor.draft.body, body);

        std::fs::write(&file, "GET /_cluster/health")?;
        assert!(bench.read_editor(&file).is_none());
        assert_eq!(bench.editors.len(), 1);
        Ok(())
    }
}
