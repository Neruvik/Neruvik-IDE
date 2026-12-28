use super::{
    card, copyable_text, field, health_color, indices,
    layout::{ROW_HEIGHT, TableColumn, badge, cell, column, grid, tab},
    plugin_view::Region,
    section_title, shards_view,
};
use crate::button::{ActionButton, IconButton};
use crate::ui::menu_icons::MenuIcon;
use crate::{elasticsearch, pal};
use egui::{Align2, Color32, Context, FontId, Pos2, RichText, Sense, Shape, Stroke, Ui};
use neruvik_plugin_api::elastic::{OVERVIEW_PLAN, OverviewPlan};
use neruvik_plugin_api::ui::Event;
use neruvik_plugin_host::{Effect, RequestOptions};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_AGE: Duration = Duration::from_mins(30);
#[derive(Default)]
pub(super) struct Dashboard {
    health: Value,
    health_path: String,
    indices: Value,
    shards: Value,
    index_error: Option<String>,
    shard_error: Option<String>,
    index_filter: String,
    index_status: Option<&'static str>,
    shard_filter: String,
    overview_tab: OverviewTab,
    response_curl: bool,
    matrix_page: usize,
    pub(super) version: Option<String>,
    history: VecDeque<Sample>,
    job: Option<Receiver<Result<Reading, String>>>,
    next_sample: Option<Instant>,
    window_minutes: u16,
    selected_node: Option<String>,
    health_error: Option<String>,
    stats_error: Option<String>,
    stats_warning: Option<String>,
    without_shard_stats: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum OverviewTab {
    #[default]
    Matrix,
    List,
    Nodes,
}

impl OverviewTab {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "matrix" => Some(Self::Matrix),
            "list" => Some(Self::List),
            "nodes" => Some(Self::Nodes),
            _ => None,
        }
    }
}

struct Reading {
    health: Result<Value, String>,
    health_path: String,
    indices: Result<Value, String>,
    shards: Result<Value, String>,
    version: Option<String>,
    stats: Result<Sample, String>,
    without_shard_stats: bool,
}

struct Sample {
    time: Instant,
    nodes: BTreeMap<String, Node>,
    failed_nodes: u64,
}

#[derive(Deserialize, Default)]
struct NodeStats {
    #[serde(default)]
    nodes: BTreeMap<String, Value>,
    #[serde(rename = "_nodes", default)]
    summary: Value,
}

struct Node {
    name: String,
    roles: String,
    cpu: Option<u8>,
    ram: Option<u8>,
    heap: Option<u8>,
    disk: Option<u8>,
    disk_available: Option<u64>,
    disk_total: Option<u64>,
    heap_used: Option<u64>,
    heap_max: Option<u64>,
    shards: Option<u64>,
}

#[derive(Clone, Copy)]
enum Measure {
    Cpu,
    Heap,
    Disk,
}

impl Measure {
    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Cpu => "CPU".into(),
            Self::Heap => t!("es_dashboard.jvm_memory"),
            Self::Disk => t!("es_dashboard.disk"),
        }
    }

    fn percent(self, node: &Node) -> Option<u8> {
        match self {
            Self::Cpu => node.cpu,
            Self::Heap => node.heap,
            Self::Disk => node.disk,
        }
    }
}

impl Dashboard {
    pub(super) fn ready(&self) -> bool {
        self.job.is_none() && self.next_sample.is_none_or(|next| Instant::now() >= next)
    }

    pub(super) fn start(
        &mut self,
        ctx: &Context,
        client: elasticsearch::Client,
        config: elasticsearch::Config,
        root: PathBuf,
        environment: String,
    ) {
        if self.job.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.next_sample = Some(Instant::now() + SAMPLE_INTERVAL);
        let include_version = self.version.is_none();
        let without_shard_stats = self.without_shard_stats;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = read_cluster(
                &client,
                &config,
                &root,
                &environment,
                include_version,
                without_shard_stats,
            );
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll(&mut self) {
        let Some(result) = self.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => {
                Some(Err(t!("es_dashboard.fetch_interrupted").into_owned()))
            }
            Err(TryRecvError::Empty) => None,
        }) else {
            return;
        };
        self.job = None;
        let reading = match result {
            Ok(reading) => reading,
            Err(error) => {
                self.health_error = Some(error);
                return;
            }
        };
        self.without_shard_stats = reading.without_shard_stats;
        self.health_path = reading.health_path;
        self.version = reading.version.or(self.version.take());
        match reading.health {
            Ok(health) => {
                self.health = health;
                self.health_error = None;
            }
            Err(error) => self.health_error = Some(error),
        }
        update_section(&mut self.indices, &mut self.index_error, reading.indices);
        update_section(&mut self.shards, &mut self.shard_error, reading.shards);
        match reading.stats {
            Ok(sample) => {
                self.stats_warning = (sample.failed_nodes > 0)
                    .then(|| crate::i18n::plural("es_dashboard.no_response", sample.failed_nodes));
                self.stats_error = None;
                self.history.push_back(sample);
            }
            Err(error) => self.stats_error = Some(error),
        }
        let now = Instant::now();
        self.history
            .retain(|sample| now.duration_since(sample.time) <= MAX_AGE);
        while self.history.len() > 120 {
            self.history.pop_front();
        }
    }

    pub(super) fn index_names(&self) -> impl Iterator<Item = &str> {
        self.indices
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["index"].as_str())
    }

    fn node_total(&self, measure: impl Fn(&Node) -> Option<u64>) -> Option<u64> {
        self.history
            .back()?
            .nodes
            .values()
            .try_fold(0_u64, |total, node| total.checked_add(measure(node)?))
    }

    pub(super) fn name(&self) -> &str {
        self.health["cluster_name"]
            .as_str()
            .unwrap_or("Elasticsearch")
    }

    pub(super) fn show_region(
        &mut self,
        ui: &mut Ui,
        config: &elasticsearch::Config,
        source: &str,
        region: &Region<'_>,
    ) -> Option<Event> {
        match source {
            "heading" | "summary" => {
                let action = self.heading(ui, region);
                // Older workers group the cluster title and health in one region.
                if source == "summary" {
                    self.health_ui(ui);
                }
                action.or_else(|| self.ready().then(|| region.event("refresh", [])).flatten())
            }
            "health" => {
                self.health_ui(ui);
                None
            }
            "inventory" | "tables" => {
                let action = self.tables(ui, region);
                if source == "tables" {
                    self.show_trends(ui);
                }
                action
            }
            "trends" => {
                self.show_trends(ui);
                None
            }
            "shards" => {
                self.shard_panel(ui, region);
                None
            }
            "response" => {
                self.response(ui, config, region);
                None
            }
            _ => None,
        }
    }

    fn tables(&mut self, ui: &mut Ui, region: &Region<'_>) -> Option<Event> {
        if self.overview_tab == OverviewTab::Nodes {
            self.node_table(ui, true);
            return None;
        }
        if ui.available_width() >= 840.0 {
            let width = ui.available_width() - ui.spacing().item_spacing.x;
            let left = width * 0.53;
            ui.horizontal_top(|ui| {
                let action = column(ui, left, |ui| self.index_table(ui, region));
                column(ui, width - left, |ui| self.node_table(ui, false));
                action
            })
            .inner
        } else {
            let action = self.index_table(ui, region);
            self.node_table(ui, false);
            action
        }
    }

    fn show_trends(&mut self, ui: &mut Ui) {
        if self.overview_tab == OverviewTab::Nodes {
            self.trends_header(ui);
            self.trends(ui);
        }
    }

    fn heading(&self, ui: &mut Ui, region: &Region<'_>) -> Option<Event> {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t!("es_dashboard.cluster"))
                    .size(19.0)
                    .strong(),
            );
            if let Some(status) = self.health["status"].as_str() {
                let color = health_color(status);
                badge(
                    ui,
                    RichText::new(cluster_status(status)).color(color).strong(),
                    color,
                );
            }
            if self.job.is_some() {
                ui.spinner();
                ui.label(t!("es_dashboard.fetching"));
            } else if let Some(sample) = self.history.back() {
                ui.label(
                    RichText::new(t!(
                        "es_dashboard.last_sample",
                        age = sample.time.elapsed().as_secs()
                    ))
                    .color(pal().muted),
                );
            }
            for (id, label) in region.buttons() {
                let available = id != "refresh" || self.job.is_none();
                if ui
                    .add_enabled(
                        available && region.enabled,
                        ActionButton::secondary(label).toolbar(),
                    )
                    .clicked()
                {
                    return region.event(id, []);
                }
            }
            None
        })
        .inner
    }

    fn index_table(&mut self, ui: &mut Ui, region: &Region<'_>) -> Option<Event> {
        card(ui, |ui| {
            ui.set_min_height(192.0);
            let rows = self.indices.as_array().map_or(&[][..], Vec::as_slice);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{} ({})", t!("es.page.indices"), rows.len())).strong(),
                );
                ui.add(field(
                    &mut self.index_filter,
                    &t!("es_dashboard.index_filter"),
                    135.0,
                ));
                egui::ComboBox::from_id_salt("overview-index-status")
                    .width(75.0)
                    .selected_text(index_status(self.index_status))
                    .show_ui(ui, |ui| {
                        for status in [None, Some("open"), Some("close")] {
                            ui.selectable_value(
                                &mut self.index_status,
                                status,
                                index_status(status),
                            );
                        }
                    });
            });
            if let Some(error) = &self.index_error {
                ui.colored_label(pal().error, error);
            }
            let filter = self.index_filter.trim().to_lowercase();
            let matches = |row: &&Value| {
                row["index"]
                    .as_str()
                    .is_some_and(|name| name.to_lowercase().contains(&filter))
                    && self
                        .index_status
                        .is_none_or(|status| row["status"].as_str() == Some(status))
            };
            let preview: Vec<_> = [false, true]
                .into_iter()
                .flat_map(|hidden| {
                    rows.iter().filter(matches).filter(move |row| {
                        row["index"]
                            .as_str()
                            .is_some_and(|name| name.starts_with('.') == hidden)
                    })
                })
                .take(5)
                .collect();
            let index = ui
                .add_enabled_ui(
                    region.enabled && region.label("select-index").is_some(),
                    |ui| index_preview(ui, &preview),
                )
                .inner;
            if let Some(label) = region.label("indices")
                && ui
                    .add_enabled(region.enabled, egui::Link::new(label))
                    .clicked()
            {
                return region.event("indices", []);
            }
            index.and_then(|index| region.event("select-index", [("index", index)]))
        })
    }

    fn shard_panel(&mut self, ui: &mut Ui, region: &Region<'_>) {
        let declared = region.tabs();
        if !declared.is_empty()
            && !declared
                .iter()
                .any(|tab| OverviewTab::from_id(&tab.id) == Some(self.overview_tab))
        {
            let Some(first) = declared
                .iter()
                .find_map(|tab| OverviewTab::from_id(&tab.id))
            else {
                return;
            };
            self.overview_tab = first;
        }
        let width = ui.available_width();
        match self.overview_tab {
            OverviewTab::Matrix if width >= 660.0 => {
                let gap = ui.spacing().item_spacing.x;
                let chart_width = (width * 0.29).clamp(194.0, 340.0);
                ui.horizontal_top(|ui| {
                    column(ui, chart_width, |ui| shard_distribution(ui, &self.shards));
                    column(ui, width - gap - chart_width, |ui| {
                        self.shard_card(ui, region);
                    });
                });
            }
            OverviewTab::Nodes => {
                ui.horizontal_wrapped(|ui| self.shard_tabs(ui, region));
            }
            _ => {
                self.shard_card(ui, region);
                if self.overview_tab == OverviewTab::Matrix {
                    shard_distribution(ui, &self.shards);
                }
            }
        }
    }

    fn shard_tabs(&mut self, ui: &mut Ui, region: &Region<'_>) {
        let declared = region.tabs();
        let legacy = declared.is_empty().then(|| {
            [
                (OverviewTab::Matrix, t!("es_dashboard.matrix")),
                (OverviewTab::List, t!("es_dashboard.list")),
                (OverviewTab::Nodes, t!("es_dashboard.nodes")),
            ]
        });
        for (page, label) in declared
            .iter()
            .filter_map(|tab| Some((OverviewTab::from_id(&tab.id)?, tab.label.as_str())))
            .chain(
                legacy
                    .iter()
                    .flatten()
                    .map(|(page, label)| (*page, label.as_ref())),
            )
        {
            if tab(ui, label, self.overview_tab == page).clicked() {
                self.overview_tab = page;
            }
        }
    }

    fn shard_card(&mut self, ui: &mut Ui, region: &Region<'_>) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t!("es.indices.allocation")).strong());
                self.shard_tabs(ui, region);
            });
            if let Some(error) = &self.shard_error {
                ui.colored_label(pal().error, error);
            }
            match self.overview_tab {
                OverviewTab::Matrix => self.shard_matrix(ui),
                OverviewTab::List => shards_view(ui, &self.shards, &mut self.shard_filter),
                OverviewTab::Nodes => {}
            }
        });
    }

    fn response(&mut self, ui: &mut Ui, config: &elasticsearch::Config, region: &Region<'_>) {
        let tabs = || {
            region
                .tabs()
                .iter()
                .filter_map(|tab| match tab.id.as_str() {
                    "json" => Some((false, tab.label.as_str())),
                    "curl" => Some((true, tab.label.as_str())),
                    _ => None,
                })
                .chain(
                    region
                        .tabs()
                        .is_empty()
                        .then_some([(false, "JSON"), (true, "cURL")])
                        .into_iter()
                        .flatten(),
                )
        };
        if !tabs().any(|(curl, _)| curl == self.response_curl) {
            let Some((first, _)) = tabs().next() else {
                return;
            };
            self.response_curl = first;
        }
        egui::CollapsingHeader::new(t!("es_dashboard.raw_response")).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (curl, label) in tabs() {
                    ui.selectable_value(&mut self.response_curl, curl, label);
                }
            });
            if self.response_curl {
                if let Ok(command) =
                    elasticsearch::curl(config, &reqwest::Method::GET, &self.health_path, "")
                {
                    copyable_text(ui, "es-health-curl", &command);
                }
            } else if !self.health.is_null() {
                copyable_text(ui, "es-health-json", &super::queries::pretty(&self.health));
            }
        });
    }

    fn shard_matrix(&mut self, ui: &mut Ui) {
        const PAGE_SIZE: usize = 5;
        let Some(shards) = self.shards.as_array() else {
            return;
        };
        let filtered = ui
            .add(field(
                &mut self.shard_filter,
                &t!("es.shards.filter"),
                ui.available_width().min(255.0),
            ))
            .changed();
        if filtered {
            self.matrix_page = 0;
        }
        let matrix = shard_matrix(shards, &self.shard_filter);
        if matrix.is_empty() {
            ui.label(t!("es.shards.no_match"));
            return;
        }
        let nodes: BTreeSet<_> = matrix
            .values()
            .flat_map(|row| row.keys().copied())
            .collect();
        self.matrix_page = self.matrix_page.min((matrix.len() - 1) / PAGE_SIZE);
        let mut columns = vec![TableColumn::new(t!("es.indices.col_index"), 118.0, 3.0)];
        columns.extend(nodes.iter().map(|node| {
            TableColumn::new(
                node.map_or_else(|| t!("es.shards.unassigned"), Cow::Borrowed),
                100.0,
                1.0,
            )
        }));
        columns.push(TableColumn::new(t!("es_dashboard.total"), 48.0, 0.0));
        grid(ui, "es-shard-matrix", &columns, 0, |mut body| {
            for (index, row) in matrix
                .iter()
                .skip(self.matrix_page * PAGE_SIZE)
                .take(PAGE_SIZE)
            {
                body.row(ROW_HEIGHT, |mut cells| {
                    cells.col(|ui| {
                        ui.add(egui::Label::new(*index).truncate())
                            .on_hover_text(*index);
                    });
                    for node in &nodes {
                        cells.col(|ui| shard_cell(ui, row.get(node).map(Vec::as_slice)));
                    }
                    cells.col(|ui| cell(ui, row.values().map(Vec::len).sum::<usize>().to_string()));
                });
            }
        });
        if matrix.len() > PAGE_SIZE {
            ui.horizontal(|ui| {
                if ui
                    .add(
                        IconButton::new(MenuIcon::ArrowLeft, t!("es.indices.previous"))
                            .enabled(self.matrix_page > 0),
                    )
                    .clicked()
                {
                    self.matrix_page -= 1;
                }
                ui.label(t!("es.search.page", n = self.matrix_page + 1));
                if ui
                    .add_enabled(
                        (self.matrix_page + 1) * PAGE_SIZE < matrix.len(),
                        IconButton::new(MenuIcon::ArrowRight, t!("es.indices.next")),
                    )
                    .clicked()
                {
                    self.matrix_page += 1;
                }
            });
        }
    }

    pub(super) fn diagnostics(&self, ui: &mut Ui) -> bool {
        card(ui, |ui| {
            let refresh = ui
                .horizontal_wrapped(|ui| {
                    ui.strong(self.name());
                    if self.health_error.is_none()
                        && let Some(status) = self.health["status"].as_str()
                    {
                        let color = health_color(status);
                        badge(
                            ui,
                            RichText::new(cluster_status(status)).color(color).strong(),
                            color,
                        );
                    }
                    ui.add_enabled(
                        self.job.is_none(),
                        ActionButton::secondary(t!("es_dashboard.refresh")).toolbar(),
                    )
                    .clicked()
                })
                .inner;
            if let Some(error) = &self.health_error {
                ui.colored_label(pal().error, t!("es_dashboard.health_error", error = error));
            } else if self.health.is_null() {
                ui.label(t!("es_dashboard.fetching"));
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (key, label) in [
                        ("unassigned_shards", t!("es.diagnostics.unassigned")),
                        ("number_of_pending_tasks", t!("es.diagnostics.pending")),
                        ("initializing_shards", t!("es.diagnostics.initializing")),
                        ("number_of_nodes", t!("es_dashboard.nodes")),
                    ] {
                        let count = self.health[key].as_u64();
                        let warning = key != "number_of_nodes" && count.is_some_and(|n| n > 0);
                        ui.colored_label(
                            if warning { pal().amber } else { pal().ink },
                            format!("{label}: {}", indices::display_number(count)),
                        );
                    }
                });
                if self.health["timed_out"] == true {
                    ui.colored_label(pal().amber, t!("es.diagnostics.timeout"));
                }
            }
            for (label, error) in [
                (t!("es.page.indices"), &self.index_error),
                (t!("es.indices.shards"), &self.shard_error),
                (t!("es_dashboard.nodes"), &self.stats_error),
            ] {
                if let Some(error) = error {
                    ui.colored_label(pal().amber, format!("{label}: {error}"));
                }
            }
            if let Some(warning) = &self.stats_warning {
                ui.colored_label(pal().amber, warning);
            }
            refresh
        })
    }

    fn health_ui(&self, ui: &mut Ui) {
        let status = self.health["status"].as_str().unwrap_or("—");
        let counter = |key| indices::display_number(self.health[key].as_u64());
        let disk_free = self.node_total(|node| node.disk_available);
        let disk_total = self.node_total(|node| node.disk_total);
        let disk_used = disk_total
            .zip(disk_free)
            .and_then(|(total, free)| total.checked_sub(free));
        let heap_used = self.node_total(|node| node.heap_used);
        let heap_max = self.node_total(|node| node.heap_max);
        let count = self.indices.as_array().map(|rows| rows.len() as u64);
        let shards = self.health["active_shards"]
            .as_u64()
            .zip(self.health["unassigned_shards"].as_u64())
            .and_then(|(active, unassigned)| active.checked_add(unassigned))
            .and_then(|total| {
                total.checked_add(
                    self.health["initializing_shards"]
                        .as_u64()
                        .unwrap_or_default(),
                )
            });
        let replicas = self
            .shards
            .as_array()
            .map(|rows| rows.iter().filter(|row| row["prirep"] == "r").count() as u64);
        let disk = usage(disk_used, disk_total);
        let heap = usage(heap_used, heap_max);
        let metrics = [
            (
                t!("es_dashboard.cluster_health"),
                cluster_status(status).into_owned(),
                health_color(status),
                None,
            ),
            (
                t!("es.page.indices"),
                indices::display_number(count),
                pal().ink,
                None,
            ),
            (
                t!("es.indices.shards"),
                indices::display_number(shards),
                pal().ink,
                None,
            ),
            (
                t!("es.indices.col_replicas"),
                indices::display_number(replicas),
                pal().ink,
                None,
            ),
            (
                t!("es_dashboard.used_disk"),
                indices::display_size(disk_used),
                pal().ink,
                disk,
            ),
            (
                t!("es_dashboard.available_disk"),
                indices::display_size(disk_free),
                pal().ink,
                None,
            ),
            (
                t!("es_dashboard.jvm_memory"),
                indices::display_size(heap_used),
                pal().ink,
                None,
            ),
            (
                "Heap".into(),
                heap.map_or_else(|| "—".into(), |n| format!("{n}%")),
                pal().ink,
                heap,
            ),
            (
                t!("es_dashboard.nodes"),
                counter("number_of_nodes"),
                pal().ink,
                None,
            ),
        ];
        let width = ui.available_width();
        let columns = if width >= 910.0 {
            9
        } else if width >= 620.0 {
            5
        } else if width >= 350.0 {
            3
        } else {
            2
        };
        for row in metrics.chunks(columns) {
            ui.columns(columns, |areas| {
                for (area, (title, value, color, progress)) in areas.iter_mut().zip(row) {
                    super::layout::metric_card(area, title, value, *color, *progress);
                }
            });
        }
        if let Some(error) = &self.health_error {
            ui.colored_label(pal().error, t!("es_dashboard.health_error", error = error));
        }
    }

    fn trends_header(&mut self, ui: &mut Ui) -> bool {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            section_title(ui, &t!("es_dashboard.trends"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let refresh = ui
                    .add_enabled(
                        self.job.is_none(),
                        ActionButton::secondary(t!("es_dashboard.refresh")).toolbar(),
                    )
                    .clicked();
                if self.window_minutes == 0 {
                    self.window_minutes = 30;
                }
                egui::ComboBox::from_id_salt("elastic-trends-range")
                    .selected_text(t!(
                        "es_dashboard.last_minutes",
                        minutes = self.window_minutes
                    ))
                    .show_ui(ui, |ui| {
                        for minutes in [5, 15, 30] {
                            ui.selectable_value(
                                &mut self.window_minutes,
                                minutes,
                                t!("es_dashboard.last_minutes", minutes = minutes).into_owned(),
                            );
                        }
                    });
                refresh
            })
            .inner
        })
        .inner
    }

    fn trends(&self, ui: &mut Ui) {
        if let Some(error) = &self.stats_error {
            ui.colored_label(pal().error, t!("es_dashboard.stats_error", error = error));
        }
        if let Some(warning) = &self.stats_warning {
            ui.colored_label(pal().amber, warning);
        }
        let series = self.series();
        let now = Instant::now();
        let range = Duration::from_secs(u64::from(self.window_minutes) * 60);
        let measures = [Measure::Cpu, Measure::Heap, Measure::Disk];
        if ui.available_width() >= 640.0 {
            ui.columns(3, |columns| {
                for (column, measure) in columns.iter_mut().zip(measures) {
                    self.chart(column, measure, &series, now, range);
                }
            });
        } else {
            for measure in measures {
                self.chart(ui, measure, &series, now, range);
            }
        }
        if series.is_empty() || self.history.len() < 2 {
            ui.label(RichText::new(t!("es_dashboard.history_hint")).color(pal().muted));
        }
        if self.selected_node.is_none()
            && self
                .history
                .back()
                .is_some_and(|sample| sample.nodes.len() > 3)
        {
            ui.label(RichText::new(t!("es_dashboard.three_nodes_hint")).color(pal().muted));
        }
    }

    fn series(&self) -> Vec<(&str, &str, Color32)> {
        let Some(sample) = self.history.back() else {
            return Vec::new();
        };
        let colors = [pal().accent, pal().green, pal().amber];
        if let Some((id, node)) = self
            .selected_node
            .as_ref()
            .and_then(|id| sample.nodes.get_key_value(id))
        {
            return vec![(id, &node.name, colors[0])];
        }
        sample
            .nodes
            .iter()
            .take(3)
            .zip(colors)
            .map(|((id, node), color)| (id.as_str(), node.name.as_str(), color))
            .collect()
    }

    fn chart(
        &self,
        ui: &mut Ui,
        measure: Measure,
        series: &[(&str, &str, Color32)],
        now: Instant,
        range: Duration,
    ) {
        card(ui, |ui| {
            ui.label(RichText::new(measure.title()).strong().size(16.0));
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 141.0), Sense::hover());
            let plot = egui::Rect::from_min_max(
                rect.min + egui::vec2(36.0, 7.0),
                rect.max - egui::vec2(8.0, 20.0),
            );
            let painter = ui.painter_at(rect);
            draw_grid(&painter, plot, self.window_minutes);
            let mut hover = Vec::new();
            for &(id, name, color) in series {
                let mut previous: Option<(Instant, Pos2)> = None;
                let mut nearest: Option<(f32, u8)> = None;
                for sample in &self.history {
                    let age = now.duration_since(sample.time);
                    let Some(value) = sample.nodes.get(id).and_then(|node| measure.percent(node))
                    else {
                        previous = None;
                        continue;
                    };
                    if age > range {
                        continue;
                    }
                    let fraction = 1.0 - age.as_secs_f32() / range.as_secs_f32();
                    let point = egui::pos2(
                        plot.left() + fraction * plot.width(),
                        plot.bottom() - f32::from(value) / 100.0 * plot.height(),
                    );
                    if let Some((_, start)) = previous.filter(|(time, _)| {
                        sample.time.duration_since(*time) <= SAMPLE_INTERVAL * 2
                    }) {
                        painter.add(Shape::line_segment(
                            [start, point],
                            Stroke::new(1.6_f32, color),
                        ));
                    } else {
                        painter.circle_filled(point, 2.0, color);
                    }
                    previous = Some((sample.time, point));
                    if let Some(cursor) = response.hover_pos().filter(|pos| plot.contains(*pos)) {
                        let distance = (point.x - cursor.x).abs();
                        if nearest.is_none_or(|(best, _)| distance < best) {
                            nearest = Some((distance, value));
                        }
                    }
                }
                if let Some((_, value)) = nearest.filter(|(distance, _)| *distance < 12.0) {
                    hover.push(format!("{name}: {value}%"));
                }
            }
            if !hover.is_empty() {
                response.on_hover_text(hover.join("\n"));
            }
            ui.horizontal_wrapped(|ui| {
                if series.is_empty() {
                    ui.label(RichText::new(t!("es_dashboard.no_measurements")).color(pal().muted));
                }
                for &(_, name, color) in series {
                    ui.label(RichText::new(name).color(color).size(12.0));
                }
            });
        });
    }

    fn node_table(&mut self, ui: &mut Ui, details: bool) {
        card(ui, |ui| {
            if !details {
                ui.set_min_height(192.0);
            }
            let count = self.history.back().map_or(0, |sample| sample.nodes.len());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{} ({count})", t!("es_dashboard.nodes"))).strong());
                let label = if details {
                    t!("es.nav.overview")
                } else {
                    t!("es_dashboard.node_details")
                };
                if ui.link(label).clicked() {
                    self.overview_tab = if details {
                        OverviewTab::Matrix
                    } else {
                        OverviewTab::Nodes
                    };
                }
            });
            if let Some(error) = &self.stats_error {
                ui.colored_label(pal().error, t!("es_dashboard.stats_error", error = error));
            }
            if let Some(warning) = &self.stats_warning {
                ui.colored_label(pal().amber, warning);
            }
            let Some(sample) = self.history.back() else {
                return;
            };
            let columns = [
                TableColumn::new(t!("es_dashboard.col_node"), 87.0, 3.0),
                TableColumn::new(t!("es_dashboard.col_roles"), 60.0, 2.0),
                TableColumn::new("JVM", 36.0, 0.0),
                TableColumn::new("CPU", 36.0, 0.0),
                TableColumn::new(t!("es_dashboard.disk"), 36.0, 0.0),
                TableColumn::new("RAM", 36.0, 0.0),
                TableColumn::new(t!("es_dashboard.col_shards"), 42.0, 0.0),
            ];
            grid(
                ui,
                "elastic-dashboard-nodes",
                &columns,
                if details { count.min(12) } else { 0 },
                |mut body| {
                    let limit = if details { count } else { 5 };
                    for (id, node) in sample.nodes.iter().take(limit) {
                        body.row(ROW_HEIGHT, |mut row| {
                            row.col(|ui| {
                                let selected = self.selected_node.as_ref() == Some(id);
                                if ui
                                    .add(
                                        egui::Button::new(&node.name)
                                            .selected(selected)
                                            .frame(false)
                                            .truncate(),
                                    )
                                    .on_hover_text(&node.name)
                                    .clicked()
                                {
                                    self.selected_node = (!selected).then(|| id.clone());
                                }
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(&node.roles).truncate())
                                    .on_hover_text(&node.roles);
                            });
                            for value in [node.heap, node.cpu, node.disk, node.ram] {
                                row.col(|ui| percent_cell(ui, value));
                            }
                            row.col(|ui| cell(ui, indices::display_number(node.shards)));
                        });
                    }
                },
            );
        });
    }

    pub(super) fn repaint_after(&self, ctx: &Context) {
        if let Some(delay) = self
            .next_sample
            .filter(|_| self.job.is_none())
            .and_then(|next| next.checked_duration_since(Instant::now()))
        {
            ctx.request_repaint_after(delay);
        }
    }
}

fn index_status(status: Option<&str>) -> Cow<'static, str> {
    match status {
        Some("open") => t!("es.indices.status_open"),
        Some("close" | "closed") => t!("es.indices.status_closed"),
        _ => t!("es.indices.status_all"),
    }
}

fn cluster_status(status: &str) -> Cow<'static, str> {
    match status {
        "green" => t!("es_dashboard.healthy"),
        "yellow" => t!("es_dashboard.degraded"),
        "red" => t!("es_dashboard.critical"),
        _ => "—".into(),
    }
}

fn usage(used: Option<u64>, total: Option<u64>) -> Option<u8> {
    u8::try_from((u128::from(used?) * 100).checked_div(u128::from(total?))?).ok()
}

fn index_preview(ui: &mut Ui, preview: &[&Value]) -> Option<String> {
    let columns = [
        TableColumn::new(t!("es.indices.col_index"), 105.0, 4.0),
        TableColumn::new(t!("es.indices.col_documents"), 62.0, 1.0),
        TableColumn::new(t!("es.indices.col_size"), 59.0, 1.0),
        TableColumn::new(t!("es.indices.shards"), 44.0, 0.0),
        TableColumn::new(t!("es.indices.col_replicas"), 40.0, 0.0),
        TableColumn::new(t!("es.indices.col_health"), 63.0, 1.0),
    ];
    let mut index = None;
    grid(ui, "es-dashboard-indices", &columns, 0, |mut body| {
        for row in preview {
            body.row(ROW_HEIGHT, |mut cells| {
                cells.col(|ui| {
                    let name = row["index"].as_str().unwrap_or_default();
                    if ui
                        .add(egui::Button::new(name).frame(false).truncate())
                        .on_hover_text(name)
                        .clicked()
                    {
                        index = Some(name.to_owned());
                    }
                });
                cells.col(|ui| {
                    cell(
                        ui,
                        indices::display_number(indices::number(&row["docs.count"])),
                    );
                });
                cells.col(|ui| {
                    cell(
                        ui,
                        indices::display_size(indices::number(&row["store.size"])),
                    );
                });
                for key in ["pri", "rep"] {
                    cells.col(|ui| cell(ui, indices::display_number(indices::number(&row[key]))));
                }
                cells.col(|ui| {
                    let health = row["health"].as_str().unwrap_or("—");
                    cell(ui, RichText::new(health).color(health_color(health)));
                });
            });
        }
    });
    index
}

fn shard_cell(ui: &mut Ui, copies: Option<&[(&str, &str, usize)]>) {
    let Some(copies) = copies else {
        cell(ui, "—");
        return;
    };
    let label = |(shard, kind, _): &(&str, &str, usize)| format!("{}{shard}", kind.to_uppercase());
    let full = copies.iter().map(label).collect::<Vec<_>>().join(", ");
    let first = &copies[0];
    let color = if first.2 == 0 && first.1 == "r" {
        pal().accent
    } else {
        super::shard_state_colors()[first.2]
    };
    let short = if copies.len() > 2 {
        format!("{} +{}", label(first), copies.len() - 1)
    } else {
        full.clone()
    };
    ui.add(
        egui::Label::new(
            RichText::new(short)
                .color(color)
                .strong()
                .monospace()
                .size(11.0),
        )
        .truncate(),
    )
    .on_hover_text(full);
}

fn percent_cell(ui: &mut Ui, value: Option<u8>) {
    if let Some(value) = value {
        let color = if value >= 90 {
            pal().error
        } else if value >= 75 {
            pal().amber
        } else {
            pal().ink
        };
        cell(ui, RichText::new(format!("{value}%")).color(color));
    } else {
        cell(ui, "—");
    }
}

fn shard_distribution(ui: &mut Ui, data: &Value) {
    card(ui, |ui| {
        ui.set_min_height(142.0);
        ui.label(RichText::new(t!("es_dashboard.distribution")).strong());
        let Some(shards) = data.as_array().filter(|shards| !shards.is_empty()) else {
            ui.label(t!("es.shards.none"));
            return;
        };
        let primary = shards.iter().filter(|row| row["prirep"] == "p").count();
        let replica = shards.iter().filter(|row| row["prirep"] == "r").count();
        ui.horizontal(|ui| {
            shard_ring(ui, shards.len(), primary, replica);
            ui.vertical(|ui| {
                for (label, count, color) in [
                    (t!("es.shards.primary"), primary, pal().green),
                    (t!("es.shards.replica"), replica, pal().accent),
                ] {
                    let percent = count * 100 / shards.len();
                    ui.label(
                        RichText::new(format!("{label} · {count} ({percent}%)"))
                            .size(11.0)
                            .color(color),
                    );
                }
            });
        });
    });
}

fn shard_ring(ui: &mut Ui, total: usize, primary: usize, replica: usize) {
    let size = (ui.available_width() * 0.43).clamp(52.0, 99.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let center = rect.center();
    let radius = size * 0.4;
    let painter = ui.painter_at(rect);
    painter.circle_stroke(center, radius, Stroke::new(8.0_f32, pal().line));
    let mut start = -std::f32::consts::FRAC_PI_2;
    for (count, color) in [(primary, pal().green), (replica, pal().accent)] {
        if count == 0 {
            continue;
        }
        let span = std::f32::consts::TAU * count as f32 / total as f32;
        let points = (0..=48)
            .map(|step| {
                let angle = start + span * step as f32 / 48.0;
                center + egui::Vec2::angled(angle) * radius
            })
            .collect();
        painter.add(Shape::line(points, Stroke::new(8.0_f32, color)));
        start += span;
    }
    painter.text(
        center,
        Align2::CENTER_CENTER,
        total.to_string(),
        FontId::proportional(20.0),
        pal().ink,
    );
}

fn update_section(data: &mut Value, error: &mut Option<String>, result: Result<Value, String>) {
    match result {
        Ok(value) => {
            *data = value;
            *error = None;
        }
        Err(message) => *error = Some(message),
    }
}

type ShardMatrix<'a> = BTreeMap<&'a str, BTreeMap<Option<&'a str>, Vec<(&'a str, &'a str, usize)>>>;

fn shard_matrix<'a>(shards: &'a [Value], filter: &str) -> ShardMatrix<'a> {
    let mut matrix = ShardMatrix::new();
    let filter = filter.trim().to_lowercase();
    for row in shards {
        let (Some(index), Some(number), Some(kind)) = (
            row["index"].as_str(),
            row["shard"].as_str(),
            row["prirep"].as_str(),
        ) else {
            continue;
        };
        let node = row["node"]
            .as_str()
            .filter(|node| !node.is_empty() && *node != "-");
        let matches = [Some(index), node, row["state"].as_str()]
            .into_iter()
            .flatten()
            .any(|text| text.to_lowercase().contains(&filter));
        if matches {
            matrix
                .entry(index)
                .or_default()
                .entry(node)
                .or_default()
                .push((number, kind, super::shard_state_index(row)));
        }
    }
    matrix
}

fn draw_grid(painter: &egui::Painter, plot: egui::Rect, minutes: u16) {
    let line = Stroke::new(1.0_f32, pal().line);
    let font = FontId::monospace(10.0);
    for percent in [0_u8, 25, 50, 75, 100] {
        let y = plot.bottom() - f32::from(percent) / 100.0 * plot.height();
        painter.hline(plot.x_range(), y, line);
        painter.text(
            egui::pos2(plot.left() - 5.0, y),
            Align2::RIGHT_CENTER,
            format!("{percent}%"),
            font.clone(),
            pal().muted,
        );
    }
    for (fraction, label, align) in [
        (
            0.0,
            t!("es_dashboard.minutes_ago", minutes = minutes).into_owned(),
            Align2::LEFT_TOP,
        ),
        (
            0.5,
            format!("−{}:{:02}", minutes / 2, minutes % 2 * 30),
            Align2::CENTER_TOP,
        ),
        (1.0, t!("es_dashboard.now").into_owned(), Align2::RIGHT_TOP),
    ] {
        let x = plot.left() + fraction * plot.width();
        painter.vline(x, plot.y_range(), line);
        painter.text(
            egui::pos2(x, plot.bottom() + 4.0),
            align,
            label,
            font.clone(),
            pal().muted,
        );
    }
}

fn read_cluster(
    client: &elasticsearch::Client,
    config: &elasticsearch::Config,
    root: &std::path::Path,
    environment: &str,
    include_version: bool,
    mut without_shard_stats: bool,
) -> Result<Reading, String> {
    let plan: OverviewPlan = client
        .invoke(
            OVERVIEW_PLAN,
            &(),
            RequestOptions {
                locale: &rust_i18n::locale(),
                effect: Effect::ReadOnly,
                timeout: Duration::from_secs(5),
            },
        )
        .map_err(elasticsearch::plugin_error)?;
    let secret = elasticsearch::read_secret(config, root, environment)?;
    let get = |path| -> Result<Value, (u16, String)> {
        let (code, response) = elasticsearch::request(
            client,
            config,
            secret.as_deref(),
            &reqwest::Method::GET,
            path,
            "",
        )
        .map_err(|error| (0, error))?;
        if !(200..300).contains(&code) {
            return Err((code, format!("HTTP {code}")));
        }
        serde_json::from_str(&response).map_err(|error| {
            (
                code,
                t!("es_dashboard.invalid_json", error = error).into_owned(),
            )
        })
    };
    let health = match get(&plan.health) {
        Err((0, error)) => return Err(error),
        result => result.map_err(|(_, error)| error),
    };
    let stats = if without_shard_stats {
        get(&plan.stats_without_shards)
    } else {
        match get(&plan.stats) {
            Err((400, _)) => {
                without_shard_stats = true;
                get(&plan.stats_without_shards)
            }
            result => result,
        }
    };
    let stats = stats.map_err(|(_, error)| error).and_then(parse_stats);
    let version = (include_version && health.is_ok())
        .then(|| {
            get(&plan.version).ok()?.get("version")?["number"]
                .as_str()
                .map(str::to_owned)
        })
        .flatten();
    let indices = get(&plan.indices).map_err(|(_, error)| error);
    let shards = get(&plan.shards).map_err(|(_, error)| error);
    Ok(Reading {
        health,
        health_path: plan.health,
        indices,
        shards,
        version,
        stats,
        without_shard_stats,
    })
}

fn parse_stats(data: Value) -> Result<Sample, String> {
    let stats: NodeStats = serde_json::from_value(data).map_err(|error| error.to_string())?;
    let failed_nodes = stats.summary["failed"].as_u64().unwrap_or_default();
    if stats.nodes.is_empty() {
        return Err(t!("es_dashboard.no_stats").into_owned());
    }
    let nodes = stats
        .nodes
        .into_iter()
        .map(|(id, data)| {
            let total = data["fs"]["total"]["total_in_bytes"].as_u64();
            let available = data["fs"]["total"]["available_in_bytes"].as_u64();
            let disk = total.zip(available).and_then(|(total, available)| {
                let used = u128::from(total.checked_sub(available)?);
                let total = u128::from(total);
                u8::try_from((used * 100 + total / 2).checked_div(total)?).ok()
            });
            let node = Node {
                name: data["name"].as_str().unwrap_or(&id).to_owned(),
                roles: data["roles"].as_array().map_or_else(
                    || "—".into(),
                    |roles| {
                        roles
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                ),
                cpu: percent(&data["os"]["cpu"]["percent"]),
                ram: percent(&data["os"]["mem"]["used_percent"]),
                heap: percent(&data["jvm"]["mem"]["heap_used_percent"]),
                disk,
                disk_available: available,
                disk_total: total,
                heap_used: data["jvm"]["mem"]["heap_used_in_bytes"].as_u64(),
                heap_max: data["jvm"]["mem"]["heap_max_in_bytes"].as_u64(),
                shards: data["indices"]["shard_stats"]["total_count"].as_u64(),
            };
            (id, node)
        })
        .collect();
    Ok(Sample {
        time: Instant::now(),
        nodes,
        failed_nodes,
    })
}

fn percent(value: &Value) -> Option<u8> {
    u8::try_from(value.as_u64()?)
        .ok()
        .filter(|value| *value <= 100)
}

#[cfg(test)]
mod tests {
    use super::parse_stats;
    use serde_json::json;

    #[test]
    #[ignore = "requires a running unauthenticated Elasticsearch cluster"]
    fn real_cluster_dashboard_reads_health_version_and_node_metrics() -> Result<(), String> {
        let config = crate::elasticsearch::Config {
            url: std::env::var("NERUVIK_TEST_ELASTICSEARCH_URL")
                .map_err(|error| error.to_string())?,
            ..Default::default()
        };
        let host = crate::elasticsearch::test_host();
        let reading = super::read_cluster(
            &host.client(),
            &config,
            std::path::Path::new("."),
            "Local",
            true,
            false,
        )?;
        assert!(reading.version.is_some());
        assert!(
            reading.health?["number_of_nodes"]
                .as_u64()
                .is_some_and(|count| count > 0)
        );
        assert!(reading.indices?.is_array());
        assert!(reading.shards?.is_array());
        let sample = reading.stats?;
        assert!(
            sample
                .nodes
                .values()
                .all(|node| node.heap.is_some() && node.disk.is_some())
        );
        Ok(())
    }

    #[test]
    fn keeps_unavailable_metrics_distinct_from_zero_and_calculates_disk_used() -> Result<(), String>
    {
        let sample = parse_stats(json!({
            "_nodes": { "failed": 1 },
            "nodes": { "node-id": {
                "name": "node-name",
                "os": { "cpu": { "percent": -1 }, "mem": { "used_percent": 0 } },
                "jvm": { "mem": { "heap_used_percent": 41 } },
                "fs": { "total": { "total_in_bytes": 1000, "available_in_bytes": 372 } },
                "indices": { "shard_stats": { "total_count": 16 } }
            }}
        }))?;
        let node = &sample.nodes["node-id"];
        assert_eq!(
            (node.cpu, node.ram, node.heap, node.disk),
            (None, Some(0), Some(41), Some(63))
        );
        assert_eq!(node.shards, Some(16));
        assert_eq!(sample.failed_nodes, 1);
        Ok(())
    }
}
