//! The result of a search: how it went, its hits with the chosen document, and the answer as JSON.

use super::super::document::SourceJson;
use super::super::{layout, show_data};
use super::{hits, millis, pretty, scalar};
use crate::badge::{Badge, Tone};
use crate::button::IconButton;
use crate::drop_down::DropDown;
use crate::elastic_workspace::Call;
use crate::empty_state::EmptyState;
use crate::i18n::plural;
use crate::link::Link;
use crate::menu::{self, Item};
use crate::pal;
use crate::table;
use crate::tabs::{self, TabStrip};
use crate::theme::text;
use crate::ui::editor::Source;
use crate::ui::menu_icons::MenuIcon;
use egui::{
    Align, FontId, Frame, Layout, Margin, PointerButton, Rect, RichText, Sense, Stroke, Ui,
    UiBuilder, vec2,
};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::rc::Rc;

/// How many hits Elasticsearch gives back without `size`.
const USUAL: u64 = 10;
/// How many hits it gives back at most, with those it skips.
const MOST: u64 = 10_000;
/// How high the row below the hits is.
const FOOT: f32 = 30.0;
/// In less width the chosen document is below the hits.
const BESIDE: f32 = 560.0;
/// In less height too, it takes the place of the hits.
const LOW: f32 = 200.0;
/// How many fields of the documents have a column at most.
const FIELDS: usize = 8;

#[derive(Clone, Copy, Default, PartialEq)]
enum Shown {
    #[default]
    Hits,
    Aggregations,
    Json,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Order {
    #[default]
    Returned,
    Score,
    Id,
}

impl Order {
    const ALL: [Self; 3] = [Self::Returned, Self::Score, Self::Id];

    fn label(self) -> Cow<'static, str> {
        match self {
            Self::Returned => t!("es.queries.returned_order"),
            Self::Score => "_score ↓".into(),
            Self::Id => "_id ↑".into(),
        }
    }
}

#[derive(Default)]
pub(super) struct ResultControls {
    tab: Shown,
    order: Order,
    /// The place of the chosen hit in the answer.
    selected: Option<usize>,
    /// The chosen document and the whole answer, laid out when they are looked at.
    document: Option<(usize, SourceJson)>,
    answer: Option<SourceJson>,
}

impl ResultControls {
    /// Another result is shown.
    pub(super) fn forget(&mut self) {
        self.selected = None;
        self.document = None;
        self.answer = None;
    }

    /// A result takes the place of `before`.
    pub(super) fn arrived(&mut self, before: Option<&ResultView>, now: &ResultView) {
        let chosen = self.selected.and_then(|at| {
            let old = &hits(&before?.body).get(at)?["_id"];
            (&hits(&now.body).get(at)?["_id"] == old).then_some(at)
        });
        self.forget();
        self.selected = chosen;
        let aggregated = now.body["aggregations"].is_object();
        if aggregated && hits(&now.body).is_empty() {
            self.tab = Shown::Aggregations;
        } else if !aggregated && self.tab == Shown::Aggregations {
            self.tab = Shown::Hits;
        }
    }
}

/// What was pressed in a result.
pub(super) enum Pressed {
    More,
    /// The whole answer in place of the query.
    Answer,
    Document {
        index: String,
        id: String,
    },
}

pub(in super::super) struct ResultView {
    pub(in super::super) body: Value,
    pub(in super::super) sent: Value,
    pub(in super::super) target: String,
    pub(in super::super) elapsed: u128,
    pub(in super::super) raw: Rc<str>,
    method: reqwest::Method,
    curl: String,
}

impl ResultView {
    pub(in super::super) fn new(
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
            method: request.0.clone(),
            curl,
        }
    }

    /// How long it took: what the server says, or else what it took to get the answer.
    pub(super) fn took(&self) -> u64 {
        let took = self.body["took"].as_u64();
        took.unwrap_or_else(|| u64::try_from(self.elapsed).unwrap_or(u64::MAX))
    }

    /// The answer to look at: an answer in one line gets lines.
    pub(super) fn shown_json(&self) -> SourceJson {
        let lines = self.raw.trim_end().contains('\n');
        SourceJson::new(if lines {
            self.raw.to_string()
        } else {
            pretty(&self.body)
        })
    }

    fn total(&self) -> Option<u64> {
        let total = &self.body["hits"]["total"];
        total.as_u64().or_else(|| total["value"].as_u64())
    }

    /// The number of all hits, or the least there are.
    fn total_text(&self) -> Option<String> {
        let least = self.body["hits"]["total"]["relation"] == "gte";
        let hits = plural("es.search.hits", self.total()?);
        Some(if least { format!("≥ {hits}") } else { hits })
    }

    /// The same search with more hits, when there are more.
    pub(super) fn more(&self) -> Option<Call> {
        let here = hits(&self.body).len() as u64;
        let from = self.sent["from"].as_u64().unwrap_or(0);
        let least = self.body["hits"]["total"]["relation"] == "gte";
        let size = self.sent["size"].as_u64().unwrap_or(USUAL);
        let most = MOST.saturating_sub(from);
        // Fewer hits than were asked for are the last ones.
        if here == 0 || here < size || size >= most {
            return None;
        }
        if !least && self.total().is_some_and(|total| from + here >= total) {
            return None;
        }
        let mut sent = self.sent.clone();
        sent["size"] = json!((size * 2).max(50).min(most));
        let path = format!("/{}/_search", self.target);
        Some((self.method.clone(), path, sent.to_string(), "query"))
    }

    /// One line on how the search went.
    pub(in super::super) fn summary(&self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!(
                "es.queries.server_time",
                time = millis(self.body["took"].as_u64())
            ));
            if let Some(hits) = self.total_text() {
                ui.label(hits);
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

    /// What is wrong with the answer although the search ran.
    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.body["timed_out"] == true {
            problems.push(t!("es.queries.timeout").into_owned());
        }
        let failed = self.body["_shards"]["failed"].as_u64();
        if let Some(count) = failed.filter(|count| *count > 0) {
            problems.push(t!("es.queries.failed", count = count).into_owned());
        }
        problems
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui,
        controls: &mut ResultControls,
        source: &Source<'_>,
    ) -> Option<Pressed> {
        let mut pressed = None;
        let tab = self.head(ui, controls, &mut pressed);
        tabs::panel(ui, tab, |ui| match controls.tab {
            Shown::Hits => pressed = self.hits_page(ui, controls, source).or(pressed.take()),
            Shown::Aggregations => {
                let inside = Frame::new().inner_margin(Margin::same(12));
                inside.show(ui, |ui| show_data(ui, &self.body["aggregations"]));
            }
            Shown::Json => {
                let answer = &mut controls.answer;
                let answer = answer.get_or_insert_with(|| self.shown_json());
                answer.fill(ui, source, true);
            }
        });
        pressed
    }

    /// The tabs, and beside them how it went, the order and the menu.
    fn head(
        &self,
        ui: &mut Ui,
        controls: &mut ResultControls,
        pressed: &mut Option<Pressed>,
    ) -> egui::Id {
        let mut tabs = vec![(Shown::Hits, t!("es.search.results"))];
        if self.body["aggregations"].is_object() {
            tabs.push((Shown::Aggregations, t!("es.queries.aggregations")));
        }
        tabs.push((Shown::Json, "JSON".into()));
        let width = ui.available_width();
        let strip = TabStrip::new(t!("es_rest.response"), tabs)
            .inset(4.0)
            .room((width - 290.0).clamp(0.0, 420.0))
            .show(ui, &mut controls.tab);
        let rest = strip.rest.shrink2(vec2(8.0, 0.0));
        let place = UiBuilder::new()
            .id_salt("es-result-head")
            .max_rect(rest)
            .layout(Layout::right_to_left(Align::Center));
        ui.scope_builder(place, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hits = controls.tab == Shown::Hits && !hits(&self.body).is_empty();
            let roomy = rest.width() >= 400.0;
            let dots = ui.add(IconButton::new(
                MenuIcon::Dots,
                t!("es.queries.result_more"),
            ));
            menu::below(&dots).show(|ui| {
                if hits && !roomy {
                    menu::caption(ui, &t!("es.queries.order"));
                    for order in Order::ALL {
                        if menu::choice(ui, controls.order == order, order.label()).clicked() {
                            controls.order = order;
                        }
                    }
                    menu::separator(ui);
                }
                self.answer_menu(ui, pressed);
            });
            if hits && roomy {
                let orders = Order::ALL.map(|order| (order, order.label()));
                DropDown::new(t!("es.queries.order"), orders)
                    .toolbar()
                    .show(ui, &mut controls.order);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.outcome(ui);
            });
        });
        strip.selected
    }

    fn answer_menu(&self, ui: &mut Ui, pressed: &mut Option<Pressed>) {
        let open = Item::new(t!("es.queries.open_response")).icon(MenuIcon::OpenFile);
        if open.chosen(ui) {
            *pressed = Some(Pressed::Answer);
        }
        let copy = Item::new(t!("es.preview.copy_json")).icon(MenuIcon::Copy);
        if copy.chosen(ui) {
            ui.ctx().copy_text(self.raw.to_string());
        }
        if !self.curl.is_empty() && Item::new(t!("es.queries.copy_curl")).chosen(ui) {
            ui.ctx().copy_text(self.curl.clone());
        }
    }

    fn outcome(&self, ui: &mut Ui) {
        let problems = self.problems();
        let hits = self.total_text();
        if problems.is_empty() {
            let text = hits.unwrap_or_else(|| t!("es.queries.complete").into_owned());
            ui.add(Badge::new(text, Tone::Success));
        } else {
            ui.add(Badge::new(t!("es.queries.partial"), Tone::Warning));
            for problem in &problems {
                let problem = RichText::new(problem).size(text::SMALL).color(pal().amber);
                ui.add(egui::Label::new(problem).truncate());
            }
        }
        let shards = &self.body["_shards"];
        let mut about = format!("{} ms", self.took());
        if shards.is_object() {
            let shards = t!(
                "es.queries.shards",
                done = scalar(&shards["successful"]),
                all = scalar(&shards["total"])
            );
            about = format!("{about} · {shards}");
        }
        let about = RichText::new(about).size(text::SMALL).color(pal().muted);
        ui.add(egui::Label::new(about).truncate())
            .on_hover_text(t!("es.queries.client_time", time = self.elapsed));
    }

    fn hits_page(
        &self,
        ui: &mut Ui,
        controls: &mut ResultControls,
        source: &Source<'_>,
    ) -> Option<Pressed> {
        let found = hits(&self.body);
        if found.is_empty() {
            let total = &self.body["hits"]["total"];
            let none = self.total() == Some(0) && total["relation"] != "gte";
            let title = if none {
                t!("es.queries.no_matches")
            } else {
                t!("es.search.no_results")
            };
            EmptyState::new(MenuIcon::Search, title).show(ui);
            return None;
        }
        let mut pressed = self.foot(ui, found.len());
        if let Some(hit) = controls.selected.and_then(|at| found.get(at)) {
            let wide = ui.available_width() >= BESIDE;
            let line = Stroke::new(1.0_f32, pal().line);
            let frame = Frame::new().fill(pal().panel);
            if !wide && ui.available_height() < LOW {
                return self.document(ui, hit, controls, source).or(pressed);
            }
            if wide {
                let most = ui.available_width() * 0.6;
                let side = egui::Panel::right("es-hit-side")
                    .frame(frame)
                    .show_separator_line(false)
                    .resizable(true)
                    .default_size(230.0)
                    .size_range(160.0..=most)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.document(ui, hit, controls, source)
                    });
                let edge = side.response.rect;
                ui.painter().vline(edge.left(), edge.y_range(), line);
                pressed = side.inner.or(pressed);
            } else {
                let most = (ui.available_height() - 60.0).max(61.0);
                let below = egui::Panel::bottom("es-hit-below")
                    .frame(frame)
                    .show_separator_line(false)
                    .resizable(true)
                    .default_size(ui.available_height() * 0.5)
                    .size_range(60.0..=most)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.document(ui, hit, controls, source)
                    });
                let edge = below.response.rect;
                ui.painter().hline(edge.x_range(), edge.top(), line);
                pressed = below.inner.or(pressed);
            }
        }
        let opened = self.table(ui, controls);
        pressed.or(opened)
    }

    /// How many of the hits are here, and the rest.
    fn foot(&self, ui: &mut Ui, here: usize) -> Option<Pressed> {
        let mut pressed = None;
        let foot = egui::Panel::bottom("es-result-foot")
            .frame(Frame::new().inner_margin(Margin::symmetric(12, 0)))
            .show_separator_line(false)
            .resizable(false)
            .exact_size(FOOT)
            .show(ui, |ui| {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let small = |text: String| RichText::new(text).size(text::SMALL);
                    let all = self.total().unwrap_or(here as u64);
                    let count = t!("es.queries.shown", count = here, total = all);
                    ui.label(small(count.into_owned()).color(pal().muted));
                    let more = self.more().is_some();
                    if more && ui.add(Link::new(t!("es.queries.load_more"))).clicked() {
                        pressed = Some(Pressed::More);
                    }
                    if ui.available_width() >= 220.0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let hint = t!("es.queries.double_click").into_owned();
                            ui.label(small(hint).color(pal().muted));
                        });
                    }
                });
            });
        let edge = foot.response.rect;
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(edge.x_range(), edge.top(), line);
        pressed
    }

    /// The chosen hit: its ID, what can be done with it, and its fields.
    fn document(
        &self,
        ui: &mut Ui,
        hit: &Value,
        controls: &mut ResultControls,
        source: &Source<'_>,
    ) -> Option<Pressed> {
        let at = controls.selected?;
        if controls.document.as_ref().is_none_or(|(old, _)| *old != at) {
            let whole = hit.get("_source").unwrap_or(hit);
            controls.document = Some((at, SourceJson::new(pretty(whole))));
        }
        let (_, json) = controls.document.as_mut()?;
        let mut pressed = None;
        let id = scalar(&hit["_id"]);
        let index = scalar(&hit["_index"]);
        let title = if index == self.target {
            id
        } else {
            format!("{index} / {id}")
        };
        let size = vec2(ui.available_width(), 34.0);
        let (head, _) = ui.allocate_exact_size(size, Sense::hover());
        let place = UiBuilder::new()
            .max_rect(Rect::from_min_max(
                head.min + vec2(12.0, 2.0),
                head.max - vec2(6.0, 0.0),
            ))
            .layout(Layout::right_to_left(Align::Center));
        ui.scope_builder(place, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let close = IconButton::close(t!("es.queries.close_document"));
            if ui.add(close).clicked() {
                controls.selected = None;
            }
            let copy = IconButton::new(MenuIcon::Copy, t!("common.copy"));
            if ui.add(copy).clicked() {
                ui.ctx().copy_text(json.text.clone());
            }
            let open = IconButton::new(MenuIcon::Pencil, t!("es.queries.open_document"));
            if ui.add(open).clicked() {
                pressed = opened(hit);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let title_text = RichText::new(&title).monospace().size(text::SMALL);
                ui.add(egui::Label::new(title_text).truncate())
                    .on_hover_text(&title);
            });
        });
        json.fill(ui, source, false);
        pressed
    }

    fn table(&self, ui: &mut Ui, controls: &mut ResultControls) -> Option<Pressed> {
        let found = hits(&self.body);
        let rows = ordered(found, controls.order);
        let columns = Columns::of(ui, found);
        let mut pressed = None;
        let (ctx, id) = (ui.ctx().clone(), ui.scope_id().with("es-query-hits"));
        let double = ctx.input(|input| input.pointer.button_double_clicked(PointerButton::Primary));
        // The title is above the rows, and a scroll bar for the columns may be below them.
        let around = ui.visuals().table.cell_margin.sum().y;
        let high = layout::ROW_HEIGHT + around + 1.0;
        let room = ui.available_height() - 6.0;
        let fits = |rows: &usize| (*rows + 1) as f32 * high <= room;
        let visible = (1..=rows.len()).take_while(fits).last().unwrap_or(1);
        layout::grid(ui, "es-query-hits", &columns.laid, visible, |body| {
            body.rows(layout::ROW_HEIGHT, rows.len(), |mut row| {
                let place = row.index();
                let (at, hit) = rows[place];
                let selected = controls.selected == Some(at);
                let chosen = table::pick(&ctx, id, selected, &mut row, |row| {
                    row.col(|ui| {
                        table::number(ui, (place + 1).to_string());
                    });
                    row.col(|ui| {
                        table::number(ui, scalar(&hit["_score"]));
                    });
                    let name = table::name(row, &scalar(&hit["_id"]), selected, true)
                        .on_hover_text(t!("es.queries.inspect"));
                    columns.cells(row, hit);
                    name
                });
                if chosen && double {
                    controls.selected = Some(at);
                    pressed = opened(hit);
                } else if chosen {
                    controls.selected = (!selected).then_some(at);
                }
            });
        });
        pressed
    }
}

/// Opens the document of a hit.
fn opened(hit: &Value) -> Option<Pressed> {
    Some(Pressed::Document {
        index: hit["_index"].as_str()?.into(),
        id: hit["_id"].as_str()?.into(),
    })
}

fn ordered(hits: &[Value], order: Order) -> Vec<(usize, &Value)> {
    let score = |hit: &Value| hit["_score"].as_f64().unwrap_or(f64::NEG_INFINITY);
    let mut rows: Vec<_> = hits.iter().enumerate().collect();
    match order {
        Order::Returned => {}
        Order::Score => {
            rows.sort_by(|(_, first), (_, second)| score(second).total_cmp(&score(first)));
        }
        Order::Id => rows.sort_by_key(|(_, hit)| hit["_id"].as_str()),
    }
    rows
}

/// The columns of the hits after their number, score and ID.
struct Columns<'a> {
    laid: Vec<layout::TableColumn<'a>>,
    index: bool,
    /// The fields of the documents, and whether they are numbers.
    fields: Vec<(&'a str, bool)>,
    highlights: bool,
}

impl<'a> Columns<'a> {
    /// As many as there is room for. The chosen document has the other fields.
    fn of(ui: &Ui, hits: &'a [Value]) -> Self {
        let index = hits.iter().any(|hit| hit["_index"] != hits[0]["_index"]);
        let highlights = hits.iter().any(|hit| hit["highlight"].is_object());
        let fields = fields(hits);
        let mut laid = vec![
            layout::TableColumn::new("#", 26.0, 0.0).numbers(),
            layout::TableColumn::new("_score", 56.0, 0.0).numbers(),
            layout::TableColumn::new("_id", 76.0, 0.6),
        ];
        if index {
            laid.push(layout::TableColumn::new("_index", 84.0, 0.8));
        }
        if highlights {
            laid.push(layout::TableColumn::new("highlight", 120.0, 2.0));
        }
        let kept = laid.len();
        for (name, numbers) in &fields {
            let column = if *numbers {
                layout::TableColumn::new(*name, 64.0, 0.5).numbers()
            } else {
                layout::TableColumn::new(*name, 88.0, 1.0)
            };
            laid.push(column);
        }
        if fields.is_empty() {
            laid.push(layout::TableColumn::new("_source", 120.0, 3.0));
        }
        let count = layout::fitting(ui, &laid, (kept + 1).min(laid.len()));
        laid.truncate(count);
        Self {
            fields: fields.into_iter().take(count - kept).collect(),
            laid,
            index,
            highlights,
        }
    }

    fn cells(&self, row: &mut egui_extras::TableRow<'_, '_>, hit: &Value) {
        if self.index {
            row.col(|ui| cell(ui, &hit["_index"]));
        }
        if self.highlights {
            row.col(|ui| highlight_cell(ui, &hit["highlight"]));
        }
        for (field, numbers) in &self.fields {
            let value = &hit["_source"][field];
            row.col(|ui| {
                if *numbers {
                    table::number(ui, scalar(value));
                } else {
                    cell(ui, value);
                }
            });
        }
        if self.fields.is_empty() {
            row.col(|ui| cell(ui, &hit["_source"]));
        }
    }
}

/// The fields with a short value, those that name a document first, and whether they are numbers.
fn fields(hits: &[Value]) -> Vec<(&str, bool)> {
    let mut fields: Vec<(&str, bool)> = Vec::new();
    let sources = hits.iter().filter_map(|hit| hit["_source"].as_object());
    for (name, value) in sources.flatten() {
        if value.is_object() || value.is_array() || value.is_null() {
            continue;
        }
        if let Some((_, numbers)) = fields.iter_mut().find(|(field, _)| field == name) {
            *numbers &= value.is_number();
        } else {
            fields.push((name, value.is_number()));
        }
    }
    fields.sort_by_key(|(name, _)| !matches!(*name, "title" | "name"));
    fields.truncate(FIELDS);
    fields
}

fn cell(ui: &mut Ui, value: &Value) {
    layout::long_cell(ui, &scalar(value));
}

fn highlight_cell(ui: &mut Ui, highlight: &Value) {
    let fields = highlight.as_object().into_iter().flatten();
    let fragments = fields.filter_map(|(_, fragments)| fragments.as_array());
    let Some(snippet) = fragments.flatten().find_map(Value::as_str) else {
        layout::cell(ui, "—");
        return;
    };
    let snippet = snippet.replace("<em>", "").replace("</em>", "");
    let font = FontId::proportional(text::SMALL);
    let shown = RichText::new(&snippet).font(font).color(pal().amber);
    ui.add(egui::Label::new(shown).truncate())
        .on_hover_text(snippet);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(sent: &Value, total: &Value, here: usize) -> ResultView {
        let hits: Vec<_> = (0..here).map(|at| json!({"_id": at.to_string()})).collect();
        let call = (
            reqwest::Method::POST,
            "/products/_search".to_owned(),
            sent.to_string(),
            "query",
        );
        let body = json!({"hits": {"total": total, "hits": hits}});
        ResultView::new(body, &call, 1, String::new(), String::new())
    }

    #[test]
    fn more_hits_are_asked_for_while_there_are_some() {
        let size = |result: &ResultView| {
            let (_, path, body, _) = result.more()?;
            assert_eq!(path, "/products/_search");
            serde_json::from_str::<Value>(&body).expect("JSON")["size"].as_u64()
        };
        let all = json!({"query": {"match_all": {}}});
        assert_eq!(size(&result(&all, &json!(128), 10)), Some(50));
        assert_eq!(size(&result(&all, &json!(10), 10)), None);
        assert_eq!(size(&result(&all, &json!(7), 7)), None);
        let least = json!({"value": 10, "relation": "gte"});
        assert_eq!(size(&result(&all, &least, 10)), Some(50));
        let most = json!({"from": 9_900, "size": 80});
        assert_eq!(size(&result(&most, &json!(20_000), 80)), Some(100));
        assert_eq!(size(&result(&json!({"from": 120}), &json!(128), 8)), None);
    }

    #[test]
    fn fields_with_a_short_value_have_columns() {
        let hits = [
            json!({"_source": {"category": "home", "name": "Mug", "price": 19.9, "tags": ["a"]}}),
            json!({"_source": {"name": "Pen", "price": "free"}}),
            json!({"_source": {"stock": 4}}),
        ];
        let expected = [
            ("name", false),
            ("category", false),
            ("price", false),
            ("stock", true),
        ];
        assert_eq!(fields(&hits), expected);
    }
}
