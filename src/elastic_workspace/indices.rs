use super::{
    card, concrete_index, document::SourceJson, elasticsearch, encode_segment, field, health_color,
    metric, pal, show_data, table, text_cell, App, Call, Context, Page, RichText, Ui, Value,
};
use crate::ui::editor::{syntax_for, Source};
use egui::{Align, FontId, Layout, ScrollArea};
use reqwest::Method;
use std::{borrow::Cow, cmp::Reverse, collections::BTreeMap, path::Path};

pub(super) const LIST_PATH: &str =
    "/_cat/indices?format=json&bytes=b&expand_wildcards=all&h=index,status,health,docs.count,store.size,pri,rep";

pub(super) enum Supplement {
    None,
    List { metadata: Value, health: Value },
    Shards(Result<Vec<Value>, String>),
}

pub(super) fn supplement(
    config: &elasticsearch::Config,
    secret: Option<&str>,
    mode: &str,
    path: &str,
) -> Supplement {
    let get = |path: &str| {
        let (status, body) = elasticsearch::request(config, secret, Method::GET, path, "")?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        serde_json::from_str::<Value>(&body)
            .map_err(|error| t!("es_dashboard.invalid_json", error = error).into_owned())
    };
    match mode {
        "indices" => std::thread::scope(|scope| {
            let metadata = scope.spawn(|| get("/_resolve/index/*?expand_wildcards=all"));
            let health = get("/_cluster/health").unwrap_or_default();
            Supplement::List {
                metadata: metadata
                    .join()
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default(),
                health,
            }
        }),
        "index-detail" => {
            let index = path.split_once('?').map_or(path, |(path, _)| path);
            let path =
                format!("/_cat/shards{index}?format=json&h=index,shard,prirep,state,node,ip");
            Supplement::Shards(get(&path).and_then(|value| match value {
                Value::Array(rows) => Ok(rows),
                _ => Err(t!("es.indices.unavailable").into_owned()),
            }))
        }
        _ => Supplement::None,
    }
}

#[derive(Default)]
pub(super) struct View {
    rows: Vec<Value>,
    metadata: BTreeMap<String, Value>,
    health: Value,
    loaded: bool,
    filter: String,
    status: Status,
    sort: Sort,
    page: usize,
    page_size: PageSize,
    selected: Option<String>,
    details: Option<Details>,
    reload_detail: bool,
    tab: DetailTab,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    #[default]
    All,
    Open,
    Closed,
}

impl Status {
    fn label(self) -> Cow<'static, str> {
        match self {
            Self::All => t!("es.indices.status_all"),
            Self::Open => t!("es.indices.status_open"),
            Self::Closed => t!("es.indices.status_closed"),
        }
    }

    fn matches(self, row: &Value) -> bool {
        self == Self::All || row_status(row) == Some(self)
    }
}

fn row_status(row: &Value) -> Option<Status> {
    match row["status"].as_str()? {
        "open" => Some(Status::Open),
        "close" | "closed" => Some(Status::Closed),
        _ => None,
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Name,
    Documents,
    Size,
}

impl Sort {
    fn label(self) -> Cow<'static, str> {
        match self {
            Self::Name => t!("es.indices.sort_name"),
            Self::Documents => t!("es.indices.sort_documents"),
            Self::Size => t!("es.indices.sort_size"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PageSize(usize);

impl Default for PageSize {
    fn default() -> Self {
        Self(10)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum DetailTab {
    #[default]
    Mapping,
    Settings,
}

struct Details {
    metadata_loaded: bool,
    settings: Value,
    defaults: Value,
    aliases: Value,
    mapping_json: Option<SourceJson>,
    settings_json: Option<SourceJson>,
    shards: Result<Vec<Value>, String>,
}

fn pretty_json(value: Option<&Value>) -> Option<SourceJson> {
    serde_json::to_string_pretty(value?)
        .ok()
        .map(SourceJson::new)
}

impl View {
    pub(super) fn select_from_dashboard(&mut self, name: String) {
        self.clear_selection();
        self.selected = Some(name);
    }

    pub(super) fn clear_selection(&mut self) {
        self.selected = None;
        self.details = None;
        self.reload_detail = false;
        self.tab = DetailTab::Mapping;
    }

    pub(super) fn set_list(&mut self, value: Value, supplement: Supplement) {
        let Value::Array(rows) = value else { return };
        self.rows = rows;
        self.loaded = true;
        self.metadata.clear();
        self.health = Value::Null;
        if let Supplement::List { metadata, health } = supplement {
            self.health = health;
            if let Some(indices) = metadata["indices"].as_array() {
                self.metadata = indices
                    .iter()
                    .filter_map(|row| Some((row["name"].as_str()?.to_owned(), row.clone())))
                    .collect();
            }
        }
        if self.selected_row().is_some() {
            self.reload_detail = true;
        } else {
            self.clear_selection();
        }
    }

    pub(super) fn set_detail(&mut self, value: &Value, supplement: Supplement) {
        let Some(name) = self.selected.as_deref() else {
            return;
        };
        let Supplement::Shards(shards) = supplement else {
            return;
        };
        let index = value.get(name).unwrap_or(&Value::Null);
        let shards = shards.map(|mut rows| {
            rows.retain(|row| row["index"].as_str() == Some(name));
            rows
        });
        self.details = Some(Details {
            metadata_loaded: index.is_object(),
            settings: index["settings"]["index"].clone(),
            defaults: index["defaults"]["index"].clone(),
            aliases: index["aliases"].clone(),
            mapping_json: pretty_json(index.get("mappings")),
            settings_json: pretty_json(index.get("settings")),
            shards,
        });
    }

    fn selected_row(&self) -> Option<&Value> {
        let name = self.selected.as_deref()?;
        self.rows
            .iter()
            .find(|row| row["index"].as_str() == Some(name))
    }

    fn rows_for_display(&self) -> Vec<&Value> {
        let words: Vec<_> = self
            .filter
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| {
                let Some(name) = row["index"].as_str() else {
                    return false;
                };
                if !self.status.matches(row) {
                    return false;
                }
                if words.is_empty() {
                    return true;
                }
                let metadata = self.metadata.get(name);
                let name = name.to_lowercase();
                words.iter().all(|word| {
                    name.contains(word)
                        || aliases(metadata).any(|alias| alias.to_lowercase().contains(word))
                })
            })
            .collect();
        rows.sort_by_key(|row| {
            let number = match self.sort {
                Sort::Name => None,
                Sort::Documents => number(&row["docs.count"]),
                Sort::Size => number(&row["store.size"]),
            };
            (Reverse(number), row["index"].as_str())
        });
        rows
    }
}

fn aliases(metadata: Option<&Value>) -> impl Iterator<Item = &str> {
    metadata
        .and_then(|value| value["aliases"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

pub(super) fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn display_number(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |value| value.to_string())
}

pub(super) fn display_size(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return "—".into();
    };
    let mut size = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        if size < 1000.0 {
            break;
        }
        size /= 1000.0;
        unit = next;
    }
    if unit == "B" {
        format!("{bytes} {unit}")
    } else {
        format!("{size:.2} {unit}")
    }
}

pub(super) fn sum_rows(rows: &[Value], count: impl Fn(&Value) -> Option<u64>) -> Option<u64> {
    rows.iter()
        .try_fold(0_u64, |total, row| total.checked_add(count(row)?))
}

impl View {
    fn metrics(&self, ui: &mut Ui) {
        if !self.loaded {
            return;
        }
        let count = u64::try_from(self.rows.len()).unwrap_or_default();
        let documents = sum_rows(&self.rows, |row| number(&row["docs.count"]));
        let size = sum_rows(&self.rows, |row| number(&row["store.size"]));
        let replicas = sum_rows(&self.rows, |row| {
            number(&row["pri"])?.checked_mul(number(&row["rep"])?)
        });
        let active = number(&self.health["active_shards"]);
        let shards = active
            .zip(number(&self.health["initializing_shards"]))
            .zip(number(&self.health["unassigned_shards"]))
            .and_then(|((active, initializing), unassigned)| {
                let total = active.checked_add(initializing)?.checked_add(unassigned)?;
                Some(format!("{active} / {total}"))
            })
            .unwrap_or_else(|| "—".into());
        ui.horizontal_wrapped(|ui| {
            for (label, value) in [
                (t!("es.page.indices"), count.to_string()),
                (t!("es.indices.total_documents"), display_number(documents)),
                (t!("es.indices.total_size"), display_size(size)),
                (t!("es.indices.active_shards"), shards),
                (t!("es.indices.col_replicas"), display_number(replicas)),
                (
                    t!("es.indices.average_size"),
                    display_size(size.and_then(|size| size.checked_div(count))),
                ),
            ] {
                ui.allocate_ui_with_layout(
                    egui::vec2(125.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        metric(ui, &label, &value, pal().ink);
                    },
                );
            }
        });
    }

    fn filters(&mut self, ui: &mut Ui) {
        let before = (self.status, self.sort);
        let filter_changed = ui
            .add(field(&mut self.filter, &t!("es.indices.filter"), 215.0))
            .changed();
        egui::ComboBox::from_id_salt("elastic-index-status")
            .selected_text(format!(
                "{} · {}",
                t!("es.indices.col_state"),
                self.status.label()
            ))
            .show_ui(ui, |ui| {
                for status in [Status::All, Status::Open, Status::Closed] {
                    ui.selectable_value(&mut self.status, status, status.label());
                }
            });
        egui::ComboBox::from_id_salt("elastic-index-sort")
            .selected_text(self.sort.label())
            .show_ui(ui, |ui| {
                for sort in [Sort::Name, Sort::Documents, Sort::Size] {
                    ui.selectable_value(&mut self.sort, sort, sort.label());
                }
            });
        if filter_changed || before != (self.status, self.sort) {
            self.page = 0;
        }
    }

    fn list(&mut self, ui: &mut Ui) -> Option<String> {
        if !self.loaded {
            return None;
        }
        let rows = self.rows_for_display();
        let len = rows.len();
        if len == 0 {
            ui.label(t!("es.indices.no_match"));
            self.page = 0;
            return None;
        }
        let page_size = self.page_size.0;
        let page = self.page.min((len - 1) / page_size);
        let start = page * page_size;
        let end = (start + page_size).min(len);
        let mut selected = None;
        table(
            ui,
            "elastic-indices",
            &[
                t!("es.indices.col_index"),
                t!("es.indices.col_state"),
                t!("es.indices.col_documents"),
                t!("es.indices.col_size"),
                t!("es.indices.col_primaries"),
                t!("es.indices.col_replicas"),
                t!("es.indices.col_health"),
                t!("es_rest.example.aliases"),
                t!("es.indices.data_stream"),
            ],
            |ui| {
                for row in &rows[start..end] {
                    let name = row["index"].as_str().unwrap_or_default();
                    if self.row(ui, name, row) {
                        selected = Some(name.to_owned());
                    }
                    ui.end_row();
                }
            },
        );
        self.page = page;
        self.pagination(ui, start, end, len);
        selected
    }

    fn row(&self, ui: &mut Ui, name: &str, row: &Value) -> bool {
        let picked = ui
            .add_enabled_ui(concrete_index(name), |ui| {
                ui.selectable_label(self.selected.as_deref() == Some(name), name)
                    .clicked()
            })
            .inner;
        status_label(ui, row);
        text_cell(ui, row, "docs.count");
        ui.label(display_size(number(&row["store.size"])));
        text_cell(ui, row, "pri");
        text_cell(ui, row, "rep");
        let health = row["health"]
            .as_str()
            .filter(|health| !health.is_empty())
            .unwrap_or("—");
        ui.label(RichText::new(health).color(health_color(health)));
        let metadata = self.metadata.get(name);
        let alias_names = aliases(metadata).collect::<Vec<_>>().join(", ");
        ui.label(if metadata.is_none() {
            t!("es.indices.unavailable")
        } else if alias_names.is_empty() {
            Cow::Borrowed("—")
        } else {
            Cow::Borrowed(alias_names.as_str())
        });
        match metadata.and_then(|value| value["data_stream"].as_str()) {
            Some(stream) => {
                ui.label(stream);
            }
            None if metadata.is_some() => {
                ui.label("—");
            }
            None => {
                ui.label(t!("es.indices.unavailable"));
            }
        }
        picked
    }

    fn pagination(&mut self, ui: &mut Ui, start: usize, end: usize, count: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("es.indices.rows_per_page"));
            let old = self.page_size;
            egui::ComboBox::from_id_salt("elastic-index-page-size")
                .selected_text(self.page_size.0.to_string())
                .show_ui(ui, |ui| {
                    for size in [10, 25, 50] {
                        ui.selectable_value(&mut self.page_size, PageSize(size), size.to_string());
                    }
                });
            ui.label(t!(
                "es.indices.range",
                start = start + 1,
                end = end,
                count = count
            ));
            if ui
                .add_enabled(self.page > 0, egui::Button::new("‹"))
                .on_hover_text(t!("es.indices.previous"))
                .clicked()
            {
                self.page -= 1;
            }
            if ui
                .add_enabled(end < count, egui::Button::new("›"))
                .on_hover_text(t!("es.indices.next"))
                .clicked()
            {
                self.page += 1;
            }
            if old != self.page_size {
                self.page = 0;
            }
        });
    }
}

fn status_label(ui: &mut Ui, row: &Value) {
    if let Some(status) = row_status(row) {
        let color = if status == Status::Open {
            pal().green
        } else {
            pal().muted
        };
        ui.label(RichText::new(status.label()).color(color));
    } else {
        ui.label("—");
    }
}

impl View {
    fn workspace(
        &mut self,
        ui: &mut Ui,
        highlighting: &Source<'_>,
        jump_to_shards: bool,
    ) -> Option<String> {
        let width = ui.available_width();
        if self.selected.is_some() && width >= 1060.0 {
            ui.horizontal_top(|ui| {
                let left = (width - ui.spacing().item_spacing.x) * 0.72;
                let picked = ui
                    .allocate_ui_with_layout(
                        egui::vec2(left, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| self.main_column(ui, highlighting, jump_to_shards),
                    )
                    .inner;
                ui.vertical(|ui| self.sidebar(ui));
                picked
            })
            .inner
        } else {
            let picked = self.main_column(ui, highlighting, jump_to_shards);
            self.sidebar(ui);
            picked
        }
    }

    fn main_column(
        &mut self,
        ui: &mut Ui,
        highlighting: &Source<'_>,
        jump_to_shards: bool,
    ) -> Option<String> {
        let picked = self.list(ui);
        let Some(details) = &mut self.details else {
            return picked;
        };
        if ui.available_width() >= 700.0 {
            ui.columns(2, |columns| {
                details.shards_table(&mut columns[0], jump_to_shards);
                details.json_panel(&mut columns[1], &mut self.tab, highlighting);
            });
        } else {
            details.shards_table(ui, jump_to_shards);
            details.json_panel(ui, &mut self.tab, highlighting);
        }
        picked
    }

    fn sidebar(&self, ui: &mut Ui) {
        let Some(name) = &self.selected else { return };
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(name).strong().size(16.0));
                if let Some(row) = self.selected_row() {
                    status_label(ui, row);
                }
            });
            ui.separator();
            ui.label(RichText::new(t!("es.indices.summary")).strong());
            self.summary(ui);
            if let Some(details) = &self.details {
                ui.separator();
                details.allocation(ui);
            }
        });
    }

    fn summary(&self, ui: &mut Ui) {
        let row = self.selected_row().unwrap_or(&Value::Null);
        let settings = self
            .details
            .as_ref()
            .map_or(&Value::Null, |details| &details.settings);
        let defaults = self
            .details
            .as_ref()
            .map_or(&Value::Null, |details| &details.defaults);
        let analyzer = match settings["analysis"]["analyzer"].get("default") {
            Some(analyzer) => analyzer["type"].as_str().unwrap_or("default"),
            None if self
                .details
                .as_ref()
                .is_some_and(|details| details.metadata_loaded) =>
            {
                "standard"
            }
            None => "—",
        };
        let alias_names = self
            .details
            .as_ref()
            .and_then(|details| details.aliases.as_object())
            .map_or_default(|aliases| {
                aliases
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            });
        let fields = [
            (
                t!("es.indices.col_primaries"),
                display_number(
                    number(&row["pri"]).or_else(|| number(&settings["number_of_shards"])),
                ),
            ),
            (
                t!("es.indices.col_replicas"),
                display_number(
                    number(&row["rep"]).or_else(|| number(&settings["number_of_replicas"])),
                ),
            ),
            (t!("es.indices.analyzer"), analyzer.into()),
            (
                t!("es.indices.alias"),
                if alias_names.is_empty() {
                    "—".into()
                } else {
                    alias_names
                },
            ),
            (
                t!("es.indices.ilm"),
                setting_text(&settings["lifecycle"]["name"]).into(),
            ),
            (
                t!("es.indices.refresh_interval"),
                settings["refresh_interval"]
                    .as_str()
                    .unwrap_or_else(|| setting_text(&defaults["refresh_interval"]))
                    .into(),
            ),
            (
                t!("es.indices.col_size"),
                display_size(number(&row["store.size"])),
            ),
            (
                t!("es.indices.col_documents"),
                display_number(number(&row["docs.count"])),
            ),
        ];
        ui.columns(2, |columns| {
            for (position, (label, value)) in fields.iter().enumerate() {
                let ui = &mut columns[position % 2];
                ui.label(RichText::new(label.as_ref()).color(pal().muted).small());
                ui.label(RichText::new(value).strong());
                ui.add_space(6.0);
            }
        });
    }
}

fn setting_text(value: &Value) -> &str {
    value.as_str().unwrap_or("—")
}

impl Details {
    fn json_panel(&mut self, ui: &mut Ui, tab: &mut DetailTab, highlighting: &Source<'_>) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(tab, DetailTab::Mapping, t!("es.indices.mapping"));
                ui.selectable_value(tab, DetailTab::Settings, t!("es.indices.settings"));
            });
            let (id, source) = match tab {
                DetailTab::Mapping => ("mapping", &mut self.mapping_json),
                DetailTab::Settings => ("settings", &mut self.settings_json),
            };
            if let Some(source) = source {
                if ui.button(t!("es.preview.copy_json")).clicked() {
                    ui.ctx().copy_text(source.text.clone());
                }
                ui.push_id(id, |ui| source.show(ui, highlighting));
            } else {
                ui.label(t!("es.indices.unavailable"));
            }
        });
    }

    fn shards_table(&self, ui: &mut Ui, jump: bool) {
        let title = ui.label(RichText::new(t!("es.indices.shards")).strong());
        if jump {
            title.scroll_to_me(Some(Align::Min));
        }
        let Some(rows) = self.shard_rows(ui) else {
            return;
        };
        table(
            ui,
            "elastic-index-shards",
            &[
                t!("es.shards.col_shard"),
                t!("es.shards.col_node"),
                t!("es.shards.col_type"),
                t!("es.shards.col_state"),
            ],
            |ui| {
                for row in rows {
                    text_cell(ui, row, "shard");
                    text_cell(ui, row, "node");
                    ui.label(shard_role(row));
                    ui.label(RichText::new(setting_text(&row["state"])).color(shard_color(row)));
                    ui.end_row();
                }
            },
        );
        ui.label(t!("es.indices.shard_count", count = rows.len()));
    }

    fn shard_rows<'a>(&'a self, ui: &mut Ui) -> Option<&'a [Value]> {
        match &self.shards {
            Ok(rows) => Some(rows),
            Err(error) => {
                ui.label(t!("es.indices.shards_unavailable"))
                    .on_hover_text(error);
                None
            }
        }
    }

    fn allocation(&self, ui: &mut Ui) {
        ui.label(RichText::new(t!("es.indices.allocation")).strong());
        let Some(rows) = self.shard_rows(ui) else {
            return;
        };
        let assigned = rows
            .iter()
            .filter(|row| row["node"].as_str().is_some_and(|node| !node.is_empty()))
            .count();
        ui.label(t!(
            "es.indices.assigned",
            assigned = assigned,
            count = rows.len()
        ));
        ScrollArea::vertical()
            .id_salt("elastic-index-allocation")
            .max_height(280.0)
            .show(ui, |ui| {
                for row in rows {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(setting_text(&row["node"])).strong());
                            let label =
                                format!("{} · {}", shard_role(row), setting_text(&row["shard"]));
                            ui.label(RichText::new(label).color(shard_color(row)));
                        });
                        if let Some(ip) = row["ip"].as_str() {
                            ui.label(RichText::new(ip).color(pal().muted).small());
                        }
                    });
                }
            });
    }
}

fn shard_role(row: &Value) -> Cow<'static, str> {
    match row["prirep"].as_str() {
        Some("p") => t!("es.shards.primary"),
        Some("r") => t!("es.shards.replica"),
        _ => Cow::Borrowed("—"),
    }
}

fn shard_color(row: &Value) -> egui::Color32 {
    super::shard_state_colors()[super::shard_state_index(row)]
}

enum Action {
    Request(Call),
    Select(String),
    Documents,
    Refresh,
}

impl App {
    pub(super) fn load_elastic_indices(&mut self, ctx: &Context) {
        self.elastic_workspace.pending = None;
        self.elastic_workspace_request(
            ctx,
            Method::GET,
            LIST_PATH.into(),
            String::new(),
            "indices",
        );
    }

    pub(super) fn load_index_detail(&mut self, ctx: &Context, name: String) {
        let panel = &mut self.elastic_workspace;
        if panel.indices.selected.as_ref() != Some(&name) {
            panel.indices.tab = DetailTab::Mapping;
            panel.pending = None;
        }
        panel.index.clone_from(&name);
        panel.indices.details = None;
        let path = format!("/{}?include_defaults=true", encode_segment(&name));
        panel.indices.selected = Some(name);
        self.elastic_workspace_request(ctx, Method::GET, path, String::new(), "index-detail");
    }

    pub(super) fn elastic_indices_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let font = FontId::monospace(13.0);
        let highlighting = Source {
            syntax: syntax_for(&self.syntax, Path::new("index.json")),
            syntax_set: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: ui.fonts(|fonts| fonts.row_height(&font)),
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let panel = &mut self.elastic_workspace;
        panel.indices.metrics(ui);
        let action = ui
            .add_enabled_ui(panel.job.is_none(), |ui| {
                panel.indices_ui(ui, &highlighting)
            })
            .inner;
        match action {
            Some(Action::Select(name)) => self.load_index_detail(ctx, name),
            Some(Action::Documents) => {
                self.select_elastic_page(Page::Documents, ctx);
                self.run_elastic_search(ctx, 0);
            }
            Some(Action::Request((method, path, body, mode))) => {
                self.elastic_workspace_request(ctx, method, path, body, mode);
            }
            Some(Action::Refresh) => self.load_elastic_indices(ctx),
            None if panel.job.is_none() => {
                if std::mem::take(&mut panel.reload_indices) {
                    self.load_elastic_indices(ctx);
                } else if std::mem::take(&mut panel.indices.reload_detail) {
                    if let Some(name) = panel.indices.selected.clone() {
                        self.load_index_detail(ctx, name);
                    }
                }
            }
            None => {}
        }
    }
}

impl super::Panel {
    fn indices_ui(&mut self, ui: &mut Ui, highlighting: &Source<'_>) -> Option<Action> {
        let (action, jump_to_shards) = ui
            .horizontal_wrapped(|ui| {
                self.indices.filters(ui);
                self.index_toolbar(ui)
            })
            .inner;
        let picked = self.indices.workspace(ui, highlighting, jump_to_shards);
        let operations = egui::CollapsingHeader::new(t!("es.indices.operations"))
            .id_salt("elastic-index-operations")
            .show(ui, |ui| {
                let action = ui
                    .horizontal_wrapped(|ui| {
                        let create = self.index_fields(ui).map(Action::Request);
                        if ui
                            .add_enabled(
                                concrete_index(&self.index),
                                egui::Button::new(t!("es.indices.inspect")),
                            )
                            .clicked()
                        {
                            Some(Action::Select(self.index.clone()))
                        } else {
                            create
                        }
                    })
                    .inner;
                let maintenance = self.index_buttons(ui);
                let alias = self.alias_row(ui);
                if let Some(details) = &self.indices.details {
                    egui::CollapsingHeader::new(t!("es_rest.example.aliases"))
                        .id_salt("elastic-index-alias-metadata")
                        .show(ui, |ui| show_data(ui, &details.aliases));
                }
                action.or_else(|| maintenance.or(alias).map(Action::Request))
            })
            .body_returned
            .flatten();
        let confirmation = self.index_confirmation(ui).map(Action::Request);
        action
            .or(confirmation)
            .or(picked.map(Action::Select))
            .or(operations)
    }

    fn index_toolbar(&mut self, ui: &mut Ui) -> (Option<Action>, bool) {
        let mut action = ui
            .button(t!("es.indices.refresh"))
            .clicked()
            .then_some(Action::Refresh);
        let mut jump_to_shards = false;
        let Some(name) = &self.indices.selected else {
            return (action, jump_to_shards);
        };
        if ui
            .add_enabled(
                self.indices.selected_row().and_then(row_status) != Some(Status::Closed),
                egui::Button::new(t!("es.indices.show_documents")),
            )
            .clicked()
        {
            action = Some(Action::Documents);
        }
        if self.indices.details.is_some() {
            if ui.button(t!("es.indices.mapping")).clicked() {
                self.indices.tab = DetailTab::Mapping;
            }
            if ui.button(t!("es.indices.settings")).clicked() {
                self.indices.tab = DetailTab::Settings;
            }
            jump_to_shards = ui.button(t!("es.indices.shards")).clicked();
        }
        let exists = self.indices.selected_row().is_some()
            || self
                .indices
                .details
                .as_ref()
                .is_some_and(|details| details.metadata_loaded);
        if ui
            .add_enabled(
                exists,
                egui::Button::new(RichText::new(t!("es.indices.delete")).color(pal().error)),
            )
            .clicked()
        {
            self.pending_target.clone_from(name);
            self.pending = Some("delete".into());
        }
        (action, jump_to_shards)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_matches_alias_and_status_and_sorts_sizes_numerically() {
        let mut view = View::default();
        view.set_list(
            json!([
                {"index": "logs-a", "status": "open", "store.size": "80"},
                {"index": "logs-b", "status": "open", "store.size": "120"},
                {"index": "logs-c", "status": "close", "store.size": "400"},
                {"index": "archive", "status": "open", "store.size": "900"}
            ]),
            Supplement::List {
                metadata: json!({"indices": [
                    {"name":"logs-a", "aliases":["current"]},
                    {"name":"logs-b", "aliases":["current"]},
                    {"name":"logs-c", "aliases":["current"]},
                    {"name":"archive", "aliases":["historic"]}
                ]}),
                health: Value::Null,
            },
        );
        view.filter = "LOGS Current".into();
        view.status = Status::Open;
        view.sort = Sort::Size;
        let names = view
            .rows_for_display()
            .into_iter()
            .filter_map(|row| row["index"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["logs-b", "logs-a"]);
    }

    #[test]
    fn totals_preserve_unknown_counts() {
        let rows = [
            json!({"status":"open", "docs.count":"350", "store.size":"600"}),
            json!({"status":"close", "docs.count":"", "store.size":"400"}),
        ];
        assert_eq!(sum_rows(&rows, |row| number(&row["docs.count"])), None);
        assert_eq!(
            sum_rows(&rows, |row| number(&row["store.size"])),
            Some(1000)
        );
    }

    #[test]
    fn shard_details_stay_available_without_metadata_and_only_show_the_selected_index() {
        let mut view = View {
            selected: Some("products".into()),
            ..View::default()
        };
        view.set_detail(
            &Value::Null,
            Supplement::Shards(Ok(vec![
                json!({"index": "products", "shard":"0", "node":"blue"}),
                json!({"index": "archive", "shard":"0", "node":"green"}),
            ])),
        );
        let details = view.details.as_ref().expect("shard details");
        assert!(!details.metadata_loaded);
        assert!(details.mapping_json.is_none());
        let rows = details.shards.as_ref().expect("monitoring response");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["node"], "blue");
    }

    #[test]
    fn detail_reads_the_selected_index_and_retains_json_when_shards_are_forbidden() {
        let mut view = View {
            selected: Some("products".into()),
            ..View::default()
        };
        view.set_detail(
            &json!({
                "unrelated": {"mappings": {"wrong": true}},
                "products": {
                    "mappings": {"properties":{"name":{"type":"keyword"}}},
                    "settings": {"index": {"number_of_shards": "1"}},
                    "aliases":{"current":{}}
                },
            }),
            Supplement::Shards(Err("HTTP 403".into())),
        );
        let details = view.details.as_ref().expect("selected index details");
        assert!(details
            .mapping_json
            .as_ref()
            .unwrap()
            .text
            .contains("keyword"));
        assert!(!details
            .mapping_json
            .as_ref()
            .unwrap()
            .text
            .contains("wrong"));
        assert_eq!(details.settings["number_of_shards"], "1");
        assert_eq!(details.shards.as_ref().unwrap_err(), "HTTP 403");

        view.set_list(json!([{"index": "unrelated"}]), Supplement::None);
        assert!(view.selected.is_none());
        assert!(view.details.is_none());
        assert!(!view.reload_detail);
    }
}
