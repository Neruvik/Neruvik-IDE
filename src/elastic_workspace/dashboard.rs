use super::{
    card, copyable_text, field, health_color, indices, metric, section_title, shards_view, table,
    table_value, usage_bar,
};
use crate::{elasticsearch, pal};
use egui::{Align2, Color32, Context, FontId, Pos2, RichText, Sense, Shape, Stroke, Ui};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_AGE: Duration = Duration::from_mins(30);
const HEALTH_PATH: &str = "/_cluster/health";
const SHARDS_PATH: &str =
    "/_cat/shards?format=json&h=index,shard,prirep,state,docs,store,node,unassigned.reason";
const STATS_PATH: &str = concat!(
    "/_nodes/stats/os,jvm,fs,indices/shard_stats?filter_path=",
    "nodes.*.name,nodes.*.roles,nodes.*.os.cpu.percent,nodes.*.os.mem.used_percent,",
    "nodes.*.jvm.mem.heap_used_percent,nodes.*.jvm.mem.heap_used_in_bytes,nodes.*.jvm.mem.heap_max_in_bytes,",
    "nodes.*.fs.total.total_in_bytes,",
    "nodes.*.fs.total.available_in_bytes,nodes.*.indices.shard_stats.total_count,_nodes"
);
const STATS_FALLBACK: &str = concat!(
    "/_nodes/stats/os,jvm,fs?filter_path=",
    "nodes.*.name,nodes.*.roles,nodes.*.os.cpu.percent,nodes.*.os.mem.used_percent,",
    "nodes.*.jvm.mem.heap_used_percent,nodes.*.jvm.mem.heap_used_in_bytes,nodes.*.jvm.mem.heap_max_in_bytes,",
    "nodes.*.fs.total.total_in_bytes,",
    "nodes.*.fs.total.available_in_bytes,_nodes"
);

#[derive(Default)]
pub(super) struct Dashboard {
    health: Value,
    indices: Value,
    shards: Value,
    index_error: Option<String>,
    shard_error: Option<String>,
    index_filter: String,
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

struct Reading {
    health: Result<Value, String>,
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

    pub(super) fn show(&mut self, ui: &mut Ui, config: &elasticsearch::Config) -> DashboardAction {
        let mut action = DashboardAction::default();
        ui.horizontal_wrapped(|ui| {
            action.refresh = ui
                .add_enabled(
                    self.job.is_none(),
                    egui::Button::new(t!("es_dashboard.refresh")),
                )
                .clicked();
            action.diagnostics = ui.button(t!("es.nav.diagnostics")).clicked();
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
        });
        self.health_ui(ui);
        action.index = if ui.available_width() >= 880.0 {
            ui.columns(2, |cols| {
                let index = self.index_table(&mut cols[0]);
                self.node_table(&mut cols[1]);
                index
            })
        } else {
            let index = self.index_table(ui);
            self.node_table(ui);
            index
        };
        self.shard_panel(ui);
        self.response(ui, config);
        action
    }

    fn index_table(&mut self, ui: &mut Ui) -> Option<String> {
        section_title(ui, &t!("es.page.indices"));
        if let Some(error) = &self.index_error {
            ui.colored_label(pal().error, error);
        }
        let rows = self.indices.as_array()?;
        ui.add(field(
            &mut self.index_filter,
            &t!("es_dashboard.index_filter"),
            215.0,
        ));
        let filter = self.index_filter.trim().to_lowercase();
        let mut index = None;
        egui::ScrollArea::vertical()
            .id_salt("es-dashboard-index-scroll")
            .max_height(220.0)
            .show(ui, |ui| {
                table(
                    ui,
                    "es-dashboard-index-table",
                    &[
                        t!("es.indices.col_index"),
                        t!("es.indices.col_health"),
                        t!("es.indices.col_documents"),
                        t!("es.indices.col_size"),
                    ],
                    |ui| {
                        for row in rows.iter().filter(|row| {
                            row["index"]
                                .as_str()
                                .is_some_and(|name| name.contains(&filter))
                        }) {
                            let name = row["index"].as_str().unwrap_or_default();
                            if ui.link(name).clicked() {
                                index = Some(name.to_owned());
                            }
                            let health = row["health"].as_str().unwrap_or("—");
                            ui.colored_label(health_color(health), health);
                            ui.label(indices::display_number(indices::number(&row["docs.count"])));
                            ui.label(indices::display_size(indices::number(&row["store.size"])));
                            ui.end_row();
                        }
                    },
                );
            });
        index
    }

    fn shard_panel(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            section_title(ui, &t!("es.indices.allocation"));
            for (tab, label) in [
                (OverviewTab::Matrix, t!("es_dashboard.matrix")),
                (OverviewTab::List, t!("es_dashboard.list")),
                (OverviewTab::Nodes, t!("es_dashboard.nodes")),
            ] {
                ui.selectable_value(&mut self.overview_tab, tab, label);
            }
        });
        if let Some(error) = &self.shard_error {
            ui.colored_label(pal().error, error);
        }
        match self.overview_tab {
            OverviewTab::Matrix if ui.available_width() >= 730.0 => {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(230.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            shard_distribution(ui, &self.shards);
                        },
                    );
                    ui.vertical(|ui| self.shard_matrix(ui));
                });
            }
            OverviewTab::Matrix => {
                shard_distribution(ui, &self.shards);
                self.shard_matrix(ui);
            }
            OverviewTab::List => shards_view(ui, &self.shards, &mut self.shard_filter),
            OverviewTab::Nodes => {
                egui::CollapsingHeader::new(t!("es_dashboard.trends")).show(ui, |ui| {
                    self.trends_header(ui);
                    self.trends(ui);
                });
            }
        }
    }

    fn response(&mut self, ui: &mut Ui, config: &elasticsearch::Config) {
        egui::CollapsingHeader::new(t!("es_dashboard.raw_response")).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.response_curl, false, "JSON");
                ui.selectable_value(&mut self.response_curl, true, "cURL");
            });
            if self.response_curl {
                if let Ok(command) =
                    elasticsearch::curl(config, &reqwest::Method::GET, HEALTH_PATH, "")
                {
                    copyable_text(ui, "es-health-curl", &command);
                }
            } else if !self.health.is_null() {
                copyable_text(ui, "es-health-json", &super::queries::pretty(&self.health));
            }
        });
    }

    fn shard_matrix(&mut self, ui: &mut Ui) {
        let Some(shards) = self.shards.as_array() else {
            return;
        };
        let filtered = ui
            .add(field(
                &mut self.shard_filter,
                &t!("es.shards.filter"),
                275.0,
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
        self.matrix_page = self.matrix_page.min((matrix.len() - 1) / 20);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.matrix_page > 0, egui::Button::new("←"))
                .clicked()
            {
                self.matrix_page -= 1;
            }
            ui.label(t!("es.search.page", n = self.matrix_page + 1));
            if ui
                .add_enabled(
                    (self.matrix_page + 1) * 20 < matrix.len(),
                    egui::Button::new("→"),
                )
                .clicked()
            {
                self.matrix_page += 1;
            }
        });
        let mut headers = vec![t!("es.indices.col_index")];
        headers.extend(
            nodes
                .iter()
                .map(|node| node.map_or_else(|| t!("es.shards.unassigned"), Cow::Borrowed)),
        );
        table(ui, "es-shard-matrix", &headers, |ui| {
            for (index, row) in matrix.iter().skip(self.matrix_page * 20).take(20) {
                table_value(ui, index);
                for node in &nodes {
                    if let Some(copies) = row.get(node) {
                        ui.horizontal_wrapped(|ui| {
                            for (shard, kind, state) in copies {
                                let color = if *state == 0 && *kind == "r" {
                                    pal().accent
                                } else {
                                    super::shard_state_colors()[*state]
                                };
                                ui.colored_label(color, format!("{}{shard}", kind.to_uppercase()));
                            }
                        });
                    } else {
                        ui.label("—");
                    }
                }
                ui.end_row();
            }
        });
    }

    fn health_ui(&self, ui: &mut Ui) {
        let status = self.health["status"].as_str().unwrap_or("—");
        let counters = ["number_of_nodes", "active_shards", "unassigned_shards"].map(|key| {
            self.health[key]
                .as_u64()
                .map_or_else(|| "—".into(), |n| n.to_string())
        });
        let status_label = status.to_uppercase();
        let metrics = [
            (
                t!("es_dashboard.cluster_health"),
                status_label.as_str(),
                health_color(status),
            ),
            (t!("es_dashboard.nodes"), counters[0].as_str(), pal().ink),
            (
                t!("es_dashboard.active_shards"),
                counters[1].as_str(),
                pal().ink,
            ),
            (
                t!("es_dashboard.unassigned"),
                counters[2].as_str(),
                pal().ink,
            ),
        ];
        let disk_free = self.node_total(|node| node.disk_available);
        let disk_total = self.node_total(|node| node.disk_total);
        let disk_used = disk_total
            .zip(disk_free)
            .and_then(|(total, free)| total.checked_sub(free));
        let heap_used = self.node_total(|node| node.heap_used);
        let heap_max = self.node_total(|node| node.heap_max);
        let counts = [
            indices::display_number(self.indices.as_array().map(|rows| rows.len() as u64)),
            indices::display_number(
                self.shards
                    .as_array()
                    .map(|rows| rows.iter().filter(|row| row["prirep"] == "r").count() as u64),
            ),
            indices::display_size(disk_free),
            indices::display_size(disk_used),
            indices::display_size(heap_used),
            heap_used
                .zip(heap_max)
                .and_then(|(used, max)| {
                    u128::from(used)
                        .checked_mul(100)?
                        .checked_div(u128::from(max))
                })
                .map_or_else(|| "—".into(), |percent| format!("{percent}%")),
        ];
        let metrics = metrics
            .into_iter()
            .chain([
                (t!("es.page.indices"), counts[0].as_str(), pal().ink),
                (t!("es.indices.col_replicas"), counts[1].as_str(), pal().ink),
                (
                    t!("es_dashboard.available_disk"),
                    counts[2].as_str(),
                    pal().ink,
                ),
                (t!("es_dashboard.used_disk"), counts[3].as_str(), pal().ink),
                (t!("es_dashboard.jvm_memory"), counts[4].as_str(), pal().ink),
                ("Heap".into(), counts[5].as_str(), pal().ink),
            ])
            .collect::<Vec<_>>();
        let columns = if ui.available_width() >= 680.0 { 5 } else { 2 };
        for row in metrics.chunks(columns) {
            ui.columns(columns, |areas| {
                for (area, (title, value, color)) in areas.iter_mut().zip(row) {
                    metric(area, title, value, *color);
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
                        egui::Button::new(t!("es_dashboard.refresh")),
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

    fn node_table(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        section_title(ui, &t!("es_dashboard.nodes"));
        if let Some(error) = &self.stats_error {
            ui.colored_label(pal().error, t!("es_dashboard.stats_error", error = error));
        }
        if let Some(warning) = &self.stats_warning {
            ui.colored_label(pal().amber, warning);
        }
        if let Some(sample) = self.history.back() {
            table(
                ui,
                "elastic-dashboard-nodes",
                &[
                    t!("es_dashboard.col_node"),
                    t!("es_dashboard.col_roles"),
                    "CPU".into(),
                    "JVM".into(),
                    t!("es_dashboard.disk"),
                    "RAM".into(),
                    t!("es_dashboard.col_shards"),
                ],
                |ui| {
                    for (id, node) in &sample.nodes {
                        let selected = self.selected_node.as_ref() == Some(id);
                        if ui
                            .selectable_label(
                                selected,
                                RichText::new(&node.name).color(pal().accent),
                            )
                            .clicked()
                        {
                            self.selected_node = (!selected).then(|| id.clone());
                        }
                        ui.add_sized([100.0, 20.0], egui::Label::new(&node.roles).truncate())
                            .on_hover_text(&node.roles);
                        for value in [node.cpu, node.heap, node.disk, node.ram] {
                            usage_bar(ui, value);
                        }
                        ui.label(node.shards.map_or_else(|| "—".into(), |n| n.to_string()));
                        ui.end_row();
                    }
                },
            );
        }
    }

    pub(super) fn repaint_after(&self, ctx: &Context) {
        if let Some(next) = self.next_sample.filter(|_| self.job.is_none()) {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
        }
    }
}

#[derive(Default)]
pub(super) struct DashboardAction {
    pub(super) refresh: bool,
    pub(super) diagnostics: bool,
    pub(super) index: Option<String>,
}

fn shard_distribution(ui: &mut Ui, data: &Value) {
    let Some(shards) = data.as_array().filter(|shards| !shards.is_empty()) else {
        return;
    };
    let primary = shards.iter().filter(|row| row["prirep"] == "p").count();
    let replica = shards.iter().filter(|row| row["prirep"] == "r").count();
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(88.0, 88.0), Sense::hover());
            let center = rect.center();
            let radius = 35.0;
            let painter = ui.painter_at(rect);
            painter.circle_stroke(center, radius, Stroke::new(9.0_f32, pal().line));
            let mut start = -std::f32::consts::FRAC_PI_2;
            for (count, color) in [(primary, pal().green), (replica, pal().accent)] {
                if count == 0 {
                    continue;
                }
                let span = std::f32::consts::TAU * count as f32 / shards.len() as f32;
                let points = (0..=48)
                    .map(|step| {
                        let angle = start + span * step as f32 / 48.0;
                        center + egui::Vec2::angled(angle) * radius
                    })
                    .collect();
                painter.add(Shape::line(points, Stroke::new(9.0_f32, color)));
                start += span;
            }
            painter.text(
                center,
                Align2::CENTER_CENTER,
                shards.len().to_string(),
                FontId::proportional(19.0),
                pal().ink,
            );
            ui.vertical(|ui| {
                ui.colored_label(
                    pal().green,
                    format!("{} · {primary}", t!("es.shards.primary")),
                );
                ui.colored_label(
                    pal().accent,
                    format!("{} · {replica}", t!("es.shards.replica")),
                );
            });
        });
    });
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
    config: &elasticsearch::Config,
    root: &std::path::Path,
    environment: &str,
    include_version: bool,
    mut without_shard_stats: bool,
) -> Result<Reading, String> {
    let secret = elasticsearch::read_secret(config, root, environment)?;
    let get = |path| -> Result<Value, (u16, String)> {
        let (code, response) =
            elasticsearch::request(config, secret.as_deref(), reqwest::Method::GET, path, "")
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
    let health = match get(HEALTH_PATH) {
        Err((0, error)) => return Err(error),
        result => result.map_err(|(_, error)| error),
    };
    let stats = if without_shard_stats {
        get(STATS_FALLBACK)
    } else {
        match get(STATS_PATH) {
            Err((400, _)) => {
                without_shard_stats = true;
                get(STATS_FALLBACK)
            }
            result => result,
        }
    };
    let stats = stats.map_err(|(_, error)| error).and_then(parse_stats);
    let version = (include_version && health.is_ok())
        .then(|| {
            get("/?filter_path=version.number").ok()?.get("version")?["number"]
                .as_str()
                .map(str::to_owned)
        })
        .flatten();
    let indices = get(indices::LIST_PATH).map_err(|(_, error)| error);
    let shards = get(SHARDS_PATH).map_err(|(_, error)| error);
    Ok(Reading {
        health,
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
        let reading =
            super::read_cluster(&config, std::path::Path::new("."), "Local", true, false)?;
        assert!(reading.version.is_some());
        assert!(reading.health?["number_of_nodes"]
            .as_u64()
            .is_some_and(|count| count > 0));
        assert!(reading.indices?.is_array());
        assert!(reading.shards?.is_array());
        let sample = reading.stats?;
        assert!(sample
            .nodes
            .values()
            .all(|node| node.heap.is_some() && node.disk.is_some()));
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
