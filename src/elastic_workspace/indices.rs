use super::layout;
use super::{
    App, Context, RichText, Ui, Value, card, concrete_index,
    document::SourceJson,
    elasticsearch, field, health_color,
    layout::{ROW_HEIGHT, TableColumn, cell, column, grid, long_cell, metric_card},
    pal,
    plugin_view::Region,
    primary, show_data,
};
use crate::button::{ActionButton, IconButton};
use crate::dialog::{self, Answer, Confirm, Surface};
use crate::drop_down::DropDown;
use crate::empty_state::EmptyState;
use crate::section::SectionHeader;
use crate::table::{self, Order};
use crate::tabs::{self, TabStrip};
use crate::theme::text;
use crate::ui::editor::{Source, syntax_for};
use crate::ui::menu_icons::MenuIcon;
use egui::{FontId, ScrollArea};
use neruvik_plugin_api::ui::Event;
use reqwest::Method;
use std::{borrow::Cow, cmp::Reverse, collections::BTreeMap, path::Path};

pub(super) enum Supplement {
    None,
    List { metadata: Value, health: Value },
    Shards(Result<Vec<Value>, String>),
}

#[derive(Default)]
pub(super) enum Followup {
    #[default]
    None,
    List {
        metadata: String,
        health: String,
    },
    Shards(String),
}

impl Followup {
    pub(super) fn read(
        &self,
        client: &elasticsearch::Client,
        config: &elasticsearch::Config,
        secret: Option<&str>,
        success: bool,
    ) -> Supplement {
        let get = |path: &str| {
            let (status, body) =
                elasticsearch::request(client, config, secret, &Method::GET, path, "")?;
            if !(200..300).contains(&status) {
                return Err(format!("HTTP {status}"));
            }
            serde_json::from_str::<Value>(&body)
                .map_err(|error| t!("es_dashboard.invalid_json", error = error).into_owned())
        };
        match self {
            Self::List { metadata, health } if success => std::thread::scope(|scope| {
                let metadata = scope.spawn(|| get(metadata));
                let health = get(health).unwrap_or_default();
                Supplement::List {
                    metadata: metadata
                        .join()
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default(),
                    health,
                }
            }),
            Self::Shards(path) => Supplement::Shards(get(path).and_then(|value| match value {
                Value::Array(rows) => Ok(rows),
                _ => Err(t!("es.indices.unavailable").into_owned()),
            })),
            _ => Supplement::None,
        }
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
    order: Order,
    page: usize,
    page_size: PageSize,
    selected: Option<String>,
    details: Option<Details>,
    reload_detail: bool,
    tab: DetailTab,
    operations_open: bool,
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
    /// Names go from A, and numbers from the largest one. A second click reverses that.
    fn first(self) -> Order {
        match self {
            Self::Name => Order::Up,
            Self::Documents | Self::Size => Order::Down,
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
    Shards,
}

impl DetailTab {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "mapping" => Some(Self::Mapping),
            "settings" => Some(Self::Settings),
            "shards" => Some(Self::Shards),
            _ => None,
        }
    }

    fn label(self) -> Cow<'static, str> {
        match self {
            Self::Mapping => t!("es.indices.mapping"),
            Self::Settings => t!("es.indices.settings"),
            Self::Shards => t!("es.indices.shards"),
        }
    }

    fn show<'a>(
        &mut self,
        ui: &mut Ui,
        region: &'a Region<'_>,
    ) -> Option<(Cow<'a, str>, egui::Id)> {
        let name = t!("es.indices.details");
        if region.tabs().is_empty() {
            let tabs = [Self::Mapping, Self::Settings, Self::Shards];
            let tabs = tabs.map(|tab| (tab, tab.label()));
            let shown = TabStrip::new(name, tabs).show(ui, self);
            return Some((self.label(), shown.selected));
        }
        let tabs = || {
            region
                .tabs()
                .iter()
                .filter_map(|tab| Some((Self::from_id(&tab.id)?, tab.label.as_str())))
        };
        if !tabs().any(|(tab, _)| tab == *self) {
            *self = tabs().next()?.0;
        }
        let shown = TabStrip::new(name, tabs()).show(ui, self);
        let label = tabs().find_map(|(tab, label)| (tab == *self).then_some(label))?;
        Some((Cow::Borrowed(label), shown.selected))
    }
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
    fn can_manage(&self, index: &str) -> bool {
        self.selected.as_deref() == Some(index)
            && concrete_index(index)
            && (self.selected_row().is_some()
                || self
                    .details
                    .as_ref()
                    .is_some_and(|details| details.metadata_loaded))
    }

    fn operation_is_current(
        &mut self,
        index: &str,
        pending: &mut Option<String>,
        target: &str,
    ) -> bool {
        if self.operations_open
            && (self.selected.as_deref() != Some(index)
                || !concrete_index(index)
                || (pending.is_some() && target != index))
        {
            self.operations_open = false;
            *pending = None;
        }
        self.operations_open
    }

    pub(super) fn select_from_dashboard(&mut self, name: String) {
        self.clear_selection();
        self.selected = Some(name);
    }

    pub(super) fn clear_selection(&mut self) {
        self.operations_open = false;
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
        if self.order != self.sort.first() {
            rows.reverse();
        }
        rows
    }

    /// The order of the rows by this column, if they are ordered by it.
    fn order_of(&self, sort: Sort) -> Option<Order> {
        (self.sort == sort).then_some(self.order)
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
            index_heading(ui);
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
        let metrics = [
            (t!("es.page.indices"), count.to_string()),
            (t!("es.indices.total_documents"), display_number(documents)),
            (t!("es.indices.total_size"), display_size(size)),
            (t!("es_dashboard.active_shards"), shards),
            (t!("es.indices.col_replicas"), display_number(replicas)),
            (
                t!("es.indices.average_size"),
                display_size(size.and_then(|size| size.checked_div(count))),
            ),
        ];
        let width = ui.available_width();
        if width >= 1060.0 {
            let title_width = 220.0;
            let grid_width = width - title_width - ui.spacing().item_spacing.x;
            ui.horizontal_top(|ui| {
                column(ui, title_width, index_heading);
                column(ui, grid_width, |ui| metric_grid(ui, &metrics));
            });
        } else {
            index_heading(ui);
            metric_grid(ui, &metrics);
        }
    }

    fn filters(&mut self, ui: &mut Ui) {
        let before = self.status;
        let filter_changed = ui
            .add(field(&mut self.filter, &t!("es.indices.filter"), 215.0))
            .changed();
        let states = [Status::All, Status::Open, Status::Closed];
        let states = states.map(|status| (status, status.label()));
        let state = t!("es.indices.col_state");
        DropDown::new(&*state, states)
            .shown(format!("{state} · {}", self.status.label()))
            .show(ui, &mut self.status);
        if filter_changed || before != self.status {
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
            self.page = 0;
            self.nothing(ui);
            return None;
        }
        let page_size = self.page_size.0;
        let page = self.page.min((len - 1) / page_size);
        let start = page * page_size;
        let end = (start + page_size).min(len);
        let mut selected = None;
        let columns = [
            TableColumn::new(t!("es.indices.col_index"), 125.0, 4.0)
                .sorted(self.order_of(Sort::Name)),
            TableColumn::new(t!("es.indices.col_state"), 74.0, 1.0),
            TableColumn::new(t!("es.indices.col_documents"), 82.0, 1.0)
                .numbers()
                .sorted(self.order_of(Sort::Documents)),
            TableColumn::new(t!("es.indices.col_size"), 70.0, 1.0)
                .numbers()
                .sorted(self.order_of(Sort::Size)),
            TableColumn::new(t!("es.indices.col_primaries"), 50.0, 0.0).numbers(),
            TableColumn::new(t!("es.indices.col_replicas"), 50.0, 0.0).numbers(),
            TableColumn::new(t!("es.indices.col_health"), 66.0, 0.0),
            TableColumn::new(t!("es_rest.example.aliases"), 65.0, 1.0),
            TableColumn::new(t!("es.indices.data_stream"), 77.0, 1.0),
        ];
        let (ctx, id) = (ui.ctx().clone(), ui.scope_id().with("elastic-indices"));
        let pressed = card(ui, |ui| {
            // The aliases and the data stream are in the details too.
            let shown = layout::fitting(ui, &columns, 7);
            grid(ui, "elastic-indices", &columns[..shown], 0, |mut body| {
                for row in &rows[start..end] {
                    body.row(ROW_HEIGHT, |mut cells| {
                        if let Some(name) = self.row(&ctx, id, &mut cells, (row, shown)) {
                            selected = Some(name.to_owned());
                        }
                    });
                }
            })
        });
        self.page = page;
        let sorts = [Sort::Name, Sort::Documents, Sort::Size];
        let titles = [0, 2, 3];
        if let Some(at) = pressed.and_then(|at| titles.iter().position(|title| *title == at)) {
            self.order = match self.order_of(sorts[at]) {
                Some(Order::Up) => Order::Down,
                Some(Order::Down) => Order::Up,
                None => sorts[at].first(),
            };
            self.sort = sorts[at];
            self.page = 0;
        }
        self.pagination(ui, start, end, len);
        selected
    }

    /// No index is there, or none matches the filter.
    fn nothing(&mut self, ui: &mut Ui) {
        if self.rows.is_empty() {
            EmptyState::new(MenuIcon::Layers, t!("es.indices.none")).show(ui);
            return;
        }
        let clear = ActionButton::secondary(t!("es.indices.clear_filter"));
        let empty = EmptyState::new(MenuIcon::Search, t!("es.indices.no_match")).action(clear);
        if empty.show(ui) {
            self.filter.clear();
            self.status = Status::All;
        }
    }

    fn row<'a>(
        &self,
        ctx: &Context,
        id: egui::Id,
        cells: &mut egui_extras::TableRow<'_, '_>,
        (row, shown): (&'a Value, usize),
    ) -> Option<&'a str> {
        let name = row["index"].as_str().unwrap_or_default();
        let selected = self.selected.as_deref() == Some(name);
        let enabled = concrete_index(name);
        let picked = table::pick(ctx, id, selected, cells, |cells| {
            let title = table::name(cells, name, selected, enabled);
            cells.col(|ui| status_label(ui, row));
            let count = |key: &str| display_number(number(&row[key]));
            let size = display_size(number(&row["store.size"]));
            for value in [count("docs.count"), size, count("pri"), count("rep")] {
                cells.col(|ui| {
                    table::number(ui, value);
                });
            }
            cells.col(|ui| health_cell(ui, &row["health"]));
            let metadata = self.metadata.get(name);
            let unavailable = t!("es.indices.unavailable");
            let names = aliases(metadata).collect::<Vec<_>>().join(", ");
            let alias = match metadata {
                None => unavailable.as_ref(),
                Some(_) if names.is_empty() => "—",
                Some(_) => names.as_str(),
            };
            if shown > 7 {
                cells.col(|ui| long_cell(ui, alias));
            }
            let stream = metadata.map_or(unavailable.as_ref(), |value| {
                setting_text(&value["data_stream"])
            });
            if shown > 8 {
                cells.col(|ui| long_cell(ui, stream));
            }
            title
        });
        (picked && enabled).then_some(name)
    }

    fn pagination(&mut self, ui: &mut Ui, start: usize, end: usize, count: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("es.indices.rows_per_page"));
            let old = self.page_size;
            let sizes = [10, 25, 50].map(|size| (PageSize(size), size.to_string()));
            DropDown::new(t!("es.indices.rows_per_page"), sizes).show(ui, &mut self.page_size);
            ui.label(t!(
                "es.indices.range",
                start = start + 1,
                end = end,
                count = count
            ));
            if ui
                .add(
                    IconButton::new(MenuIcon::ArrowLeft, t!("es.indices.previous"))
                        .enabled(self.page > 0),
                )
                .clicked()
            {
                self.page -= 1;
            }
            if ui
                .add(
                    IconButton::new(MenuIcon::ArrowRight, t!("es.indices.next"))
                        .enabled(end < count),
                )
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

fn index_heading(ui: &mut Ui) {
    ui.label(
        RichText::new(t!("es.page.indices"))
            .strong()
            .size(text::TITLE),
    );
}

fn metric_grid(ui: &mut Ui, metrics: &[(Cow<'static, str>, String); 6]) {
    let width = ui.available_width();
    let columns = if width >= 780.0 {
        6
    } else if width >= 430.0 {
        3
    } else {
        2
    };
    for row in metrics.chunks(columns) {
        ui.columns(columns, |areas| {
            for (ui, (label, value)) in areas.iter_mut().zip(row) {
                metric_card(ui, label, value, pal().ink, None);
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
        table::state(ui, color, &status.label());
    } else {
        cell(ui, "—");
    }
}

/// The health of an index: a dot and a word, or a dash when it is not known.
pub(super) fn health_cell(ui: &mut Ui, health: &Value) {
    match health.as_str() {
        Some(health) if !health.is_empty() => table::state(ui, health_color(health), health),
        _ => cell(ui, "—"),
    }
}

impl View {
    fn workspace(
        &mut self,
        ui: &mut Ui,
        highlighting: &Source<'_>,
        region: &Region<'_>,
    ) -> Option<String> {
        let width = ui.available_width();
        if self.selected.is_some() && width >= 1060.0 {
            ui.horizontal_top(|ui| {
                let columns_width = width - ui.spacing().item_spacing.x;
                let sidebar = (columns_width * 0.245).clamp(240.0, 320.0);
                let picked = column(ui, columns_width - sidebar, |ui| {
                    self.main_column(ui, highlighting, region)
                });
                column(ui, sidebar, |ui| self.sidebar(ui));
                picked
            })
            .inner
        } else {
            let picked = self.main_column(ui, highlighting, region);
            self.sidebar(ui);
            picked
        }
    }

    fn main_column(
        &mut self,
        ui: &mut Ui,
        highlighting: &Source<'_>,
        region: &Region<'_>,
    ) -> Option<String> {
        let picked = self.list(ui);
        let (Some(name), Some(details)) = (&self.selected, &mut self.details) else {
            return picked;
        };
        let Some((label, tab)) = self.tab.show(ui, region) else {
            return picked;
        };
        tabs::panel(ui, tab, |ui| {
            ui.heading(format!("{label} · {name}"));
            ui.push_id(name, |ui| match self.tab {
                DetailTab::Shards => details.shards_table(ui),
                DetailTab::Mapping => {
                    json_panel(ui, "mapping", details.mapping_json.as_mut(), highlighting);
                }
                DetailTab::Settings => {
                    json_panel(ui, "settings", details.settings_json.as_mut(), highlighting);
                }
            });
        });
        picked
    }

    fn sidebar(&self, ui: &mut Ui) {
        let Some(name) = &self.selected else { return };
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(name).strong().size(text::HEADING)).truncate(),
                )
                .on_hover_text(name);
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
        let name = self.selected.as_deref().unwrap_or_default();
        let stream = self.metadata.get(name).unwrap_or(&Value::Null);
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
                t!("es.indices.data_stream"),
                setting_text(&stream["data_stream"]).into(),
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
                ui.add(
                    egui::Label::new(RichText::new(label.as_ref()).color(pal().muted).small())
                        .truncate(),
                )
                .on_hover_text(label.as_ref());
                ui.add(egui::Label::new(RichText::new(value).strong()).truncate())
                    .on_hover_text(value);
                ui.add_space(6.0);
            }
        });
    }
}

fn setting_text(value: &Value) -> &str {
    value.as_str().unwrap_or("—")
}

fn json_panel(ui: &mut Ui, id: &str, source: Option<&mut SourceJson>, highlighting: &Source<'_>) {
    card(ui, |ui| {
        if let Some(source) = source {
            if ui
                .add(ActionButton::secondary(t!("es.preview.copy_json")).row())
                .clicked()
            {
                ui.ctx().copy_text(source.text.clone());
            }
            ui.push_id(id, |ui| source.show(ui, highlighting));
        } else {
            ui.label(t!("es.indices.unavailable"));
        }
    });
}

impl Details {
    fn shards_table(&self, ui: &mut Ui) {
        let Some(rows) = self.shard_rows(ui) else {
            return;
        };
        let columns = [
            TableColumn::new(t!("es.shards.col_shard"), 44.0, 0.0).numbers(),
            TableColumn::new(t!("es.shards.col_node"), 90.0, 3.0),
            TableColumn::new(t!("es.shards.col_type"), 56.0, 1.0),
            TableColumn::new(t!("es.shards.col_state"), 68.0, 1.0),
        ];
        card(ui, |ui| {
            grid(
                ui,
                "elastic-index-shards",
                &columns,
                rows.len().min(12),
                |mut body| {
                    for row in rows {
                        body.row(ROW_HEIGHT, |mut cells| {
                            cells.col(|ui| {
                                table::number(ui, setting_text(&row["shard"]));
                            });
                            cells.col(|ui| {
                                let node = setting_text(&row["node"]);
                                long_cell(ui, node);
                            });
                            cells.col(|ui| cell(ui, shard_role(row)));
                            cells.col(|ui| {
                                let state = setting_text(&row["state"]);
                                table::state(ui, shard_color(row), state);
                            });
                        });
                    }
                },
            )
        });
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

impl App {
    pub(super) fn elastic_indices_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let font = FontId::monospace(text::CODE);
        let highlighting = Source {
            syntax: syntax_for(&self.syntax, Path::new("index.json")),
            syntax_set: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: ui.fonts_mut(|fonts| fonts.row_height(&font)),
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let client = self.elastic_host.client();
        let status = self.elastic_host.status();
        let panel = &mut self.elastic_workspace;
        let mut renderer = IndexUi {
            indices: &mut panel.indices,
            index: &mut panel.index,
            environment: &panel.environment,
            alias: &mut panel.alias,
            pending: &mut panel.pending,
            pending_target: &mut panel.pending_target,
            reload_indices: &mut panel.reload_indices,
        };
        let busy = panel.job.is_some();
        let action =
            panel
                .indices_view
                .show_regions(ui, &client, &status, busy, |ui, source, region| {
                    ui.add_enabled_ui(!busy || source == "metrics", |ui| {
                        renderer.show(ui, source, region, &highlighting)
                    })
                    .inner
                });
        self.apply_workspace_action(ctx, action);
    }
}

impl super::Panel {
    pub(super) fn open_index_operations(&mut self, name: &str) {
        if name == self.index && self.indices.can_manage(name) {
            self.alias.clear();
            self.pending = None;
            self.indices.operations_open = true;
        }
    }

    pub(super) fn prepare_index_detail(&mut self, name: String) {
        if self.indices.selected.as_ref() != Some(&name) {
            self.indices.tab = DetailTab::Mapping;
            self.pending = None;
        }
        self.index.clone_from(&name);
        self.indices.details = None;
        self.indices.selected = Some(name);
    }
}

struct IndexUi<'a> {
    indices: &'a mut View,
    index: &'a mut String,
    environment: &'a str,
    alias: &'a mut String,
    pending: &'a mut Option<String>,
    pending_target: &'a mut String,
    reload_indices: &'a mut bool,
}

impl IndexUi<'_> {
    fn show(
        &mut self,
        ui: &mut Ui,
        source: &str,
        region: &Region<'_>,
        highlighting: &Source<'_>,
    ) -> Option<Event> {
        match source {
            "metrics" => {
                self.indices.metrics(ui);
                None
            }
            "browser" => self.browser(ui, highlighting, region),
            "create" => self.create(ui, region),
            "operations" => self.operations(ui, region),
            _ => None,
        }
    }

    fn browser(
        &mut self,
        ui: &mut Ui,
        highlighting: &Source<'_>,
        region: &Region<'_>,
    ) -> Option<Event> {
        let Self {
            indices,
            index,
            reload_indices,
            ..
        } = self;
        let (toolbar, picked) = ui
            .add_enabled_ui(region.enabled, |ui| {
                let toolbar = ui
                    .horizontal_wrapped(|ui| {
                        indices.filters(ui);
                        index_toolbar(ui, indices, index, region)
                    })
                    .inner;
                (toolbar, indices.workspace(ui, highlighting, region))
            })
            .inner;
        if let Some(action) =
            toolbar.or_else(|| picked.and_then(|name| region.event("inspect", [("index", name)])))
        {
            return Some(action);
        }
        if **reload_indices && let Some(event) = region.event("load-indices", []) {
            **reload_indices = false;
            return Some(event);
        }
        if indices.reload_detail
            && let Some(name) = &indices.selected
            && let Some(event) = region.event("inspect", [("index", name.clone())])
        {
            indices.reload_detail = false;
            return Some(event);
        }
        None
    }

    fn create(&mut self, ui: &mut Ui, region: &Region<'_>) -> Option<Event> {
        let Self {
            indices,
            index,
            pending,
            ..
        } = self;
        SectionHeader::new(t!("es.indices.create_inspect"))
            .fold(ui, "elastic-index-create", false, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(field(index, &t!("es.indices.name"), 200.0))
                        .changed()
                    {
                        indices.clear_selection();
                        **pending = None;
                    }
                    ui.add_enabled_ui(region.enabled && concrete_index(index), |ui| {
                        if let Some(label) = region.label("create-index")
                            && primary(ui, label).clicked()
                        {
                            return region.event("create-index", [("index", index.clone())]);
                        }
                        if let Some(label) = region.label("inspect-name")
                            && ui.add(ActionButton::secondary(label)).clicked()
                        {
                            return region.event("inspect-name", [("index", index.clone())]);
                        }
                        None
                    })
                    .inner
                })
                .inner
            })
            .flatten()
    }

    fn operations(&mut self, ui: &mut Ui, region: &Region<'_>) -> Option<Event> {
        let Self {
            indices,
            index,
            environment,
            alias,
            pending,
            pending_target,
            ..
        } = self;
        let index = index.as_str();
        if !indices.operation_is_current(index, pending, pending_target) {
            return None;
        }
        let ctx = ui.ctx();
        // The question takes the place of the actions, which come back when it is cancelled.
        if let Some(operation) = pending.clone() {
            let answer = confirm(ctx, &operation, pending_target, environment, region)?;
            **pending = None;
            if answer != Answer::Confirm {
                return None;
            }
            indices.operations_open = false;
            return region.event(&operation, [("index", pending_target.clone())]);
        }
        let title = t!("es.indices.actions_for", index = index);
        let surface = Surface::new("elastic-index-actions", 440.0).name(title.clone());
        let answer = surface.show(ctx, None, |ui, _| {
            dialog::heading(ui, &title);
            ui.label(*environment);
            ui.separator();
            let maintenance = maintenance_buttons(ui, index, pending, pending_target, region);
            let alias = aliases_buttons(ui, index, alias, region);
            if let Some(details) = &indices.details {
                SectionHeader::new(t!("es_rest.example.aliases")).fold(
                    ui,
                    "elastic-index-alias-metadata",
                    false,
                    |ui| {
                        ScrollArea::vertical()
                            .max_height(150.0)
                            .show(ui, |ui| show_data(ui, &details.aliases));
                    },
                );
            }
            let mut cancelled = false;
            dialog::buttons(ui, |ui| {
                for delete in dialog::from_right(ui.ctx(), [true, false]) {
                    if !delete {
                        let cancel = ActionButton::secondary(t!("common.cancel"));
                        cancelled = ui.add(cancel).clicked();
                    } else if let Some(label) = region.label("delete-index") {
                        let button = ActionButton::danger_outlined(label);
                        if ui.add(button.enabled(region.enabled)).clicked() {
                            **pending_target = index.into();
                            **pending = Some("delete-index".into());
                        }
                    }
                }
            });
            let event = maintenance.or(alias);
            (event.is_some() || cancelled).then_some(event)
        });
        if answer.is_some() {
            indices.operations_open = false;
            **pending = None;
        }
        answer.flatten()
    }
}

/// Asks before an index is deleted or closed.
fn confirm(
    ctx: &Context,
    operation: &str,
    target: &str,
    environment: &str,
    region: &Region<'_>,
) -> Option<Answer> {
    let delete = operation == "delete-index";
    let (title, details) = if delete {
        ("es.indices.confirm_delete", t!("es.indices.delete_details"))
    } else {
        ("es.indices.confirm_close", t!("es.indices.close_details"))
    };
    let title = t!(title, index = target, cluster = environment);
    let action = region.label(operation).unwrap_or_default();
    let question = Confirm::new("elastic-index-confirm", title, action).enabled(region.enabled);
    let question = if delete {
        question.danger()
    } else {
        question.caution()
    };
    question.show(ctx, |ui| {
        ui.label(details);
    })
}

fn maintenance_buttons(
    ui: &mut Ui,
    index: &str,
    pending: &mut Option<String>,
    target: &mut String,
    region: &Region<'_>,
) -> Option<Event> {
    ui.horizontal_wrapped(|ui| {
        for id in ["refresh-index", "open-index", "close-index"] {
            if let Some(label) = region.label(id)
                && ui
                    .add_enabled(region.enabled, ActionButton::secondary(label))
                    .clicked()
            {
                if id == "close-index" {
                    *target = index.into();
                    *pending = Some(id.into());
                    return None;
                }
                return region.event(id, [("index", index.into())]);
            }
        }
        None
    })
    .inner
}

fn aliases_buttons(
    ui: &mut Ui,
    index: &str,
    alias: &mut String,
    region: &Region<'_>,
) -> Option<Event> {
    ui.horizontal_wrapped(|ui| {
        ui.add(field(alias, &t!("es.indices.alias"), 170.0));
        for id in ["add-alias", "remove-alias"] {
            if let Some(label) = region.label(id)
                && ui
                    .add_enabled(
                        region.enabled && concrete_index(alias),
                        ActionButton::secondary(label),
                    )
                    .clicked()
            {
                return region.event(id, [("index", index.into()), ("alias", alias.clone())]);
            }
        }
        None
    })
    .inner
}

fn index_toolbar(ui: &mut Ui, indices: &View, index: &str, region: &Region<'_>) -> Option<Event> {
    for (id, label) in region.buttons() {
        let enabled = match id {
            "load-indices" => true,
            "documents" if indices.selected.is_some() => {
                indices.selected_row().and_then(row_status) != Some(Status::Closed)
            }
            "manage" if indices.selected.is_some() => indices.can_manage(index),
            _ => continue,
        };
        if ui
            .add_enabled(enabled, ActionButton::secondary(label).toolbar())
            .clicked()
        {
            return if id == "manage" {
                region.event(id, [("index", index.to_owned())])
            } else {
                region.event(id, [])
            };
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use serde_json::json;

    #[test]
    fn changed_selection_cancels_pending_index_action() {
        let mut panel = super::super::Panel {
            index: "products".into(),
            indices: View {
                selected: Some("products".into()),
                operations_open: true,
                ..View::default()
            },
            pending_target: "archive".into(),
            pending: Some("delete".into()),
            ..super::super::Panel::default()
        };
        assert!(!panel.indices.operation_is_current(
            &panel.index,
            &mut panel.pending,
            &panel.pending_target
        ));
        assert!(!panel.indices.operations_open);
        assert!(panel.pending.is_none());
    }

    #[test]
    fn metric_cards_align_and_keep_sizes_on_one_line_across_widths() {
        let ctx = Context::default();
        let metrics = [
            ("Indices".into(), "11".into()),
            ("Total documents".into(), "65".into()),
            ("Total size".into(), "185.78 KB".into()),
            ("Active shards".into(), "23 / 24".into()),
            ("Replicas".into(), "1".into()),
            ("Average Size".into(), "16.89 KB".into()),
        ];
        for (width, columns) in [(1090.0, 6), (610.0, 3), (356.0, 2)] {
            let frame = || {
                ctx.run_ui_quiet(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 420.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            super::super::layout::compact(ui);
                            metric_grid(ui, &metrics);
                        });
                    },
                )
            };
            let _ = frame();
            let output = frame();
            let positions: Vec<_> = metrics
                .iter()
                .map(|(_, value)| {
                    let text = output
                        .shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(text) if text.galley.text() == value => Some(text),
                            _ => None,
                        })
                        .expect("metric value is displayed");
                    assert_eq!(text.galley.rows.len(), 1, "{value} wraps at {width} points");
                    assert!(!text.galley.elided, "{value} is clipped at {width} points");
                    text.pos
                })
                .collect();
            for row in positions.chunks(columns) {
                for pair in row.windows(2) {
                    assert!(
                        (pair[0].y - pair[1].y).abs() < 0.1,
                        "uneven row at {width} points"
                    );
                    assert!(pair[0].x < pair[1].x);
                }
            }
        }
    }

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
        view.order = Order::Down;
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
        assert!(
            details
                .mapping_json
                .as_ref()
                .unwrap()
                .text
                .contains("keyword")
        );
        assert!(
            !details
                .mapping_json
                .as_ref()
                .unwrap()
                .text
                .contains("wrong")
        );
        assert_eq!(details.settings["number_of_shards"], "1");
        assert_eq!(details.shards.as_ref().unwrap_err(), "HTTP 403");

        view.set_list(json!([{"index": "unrelated"}]), Supplement::None);
        assert!(view.selected.is_none());
        assert!(view.details.is_none());
        assert!(!view.reload_detail);
    }
}
