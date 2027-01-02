use super::layout::{self, TableColumn};
use super::queries::{ResultView, hits, pretty, query_clause, scalar};
use super::{App, card, copyable_text, field, plugin_view::Region, primary, section_title};
use crate::drop_down::DropDown;
use crate::message::Message;
use crate::pal;
use crate::section::SectionHeader;
use crate::segmented::Segmented;
use crate::table;
use crate::tabs::{self, TabStrip};
use crate::text_field::TextField;
use egui::{Context, RichText, Ui};
use neruvik_plugin_api::ui::Event;
use serde_json::{Value, json};

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Profile,
    Shards,
    Cost,
    Ranking,
    Explain,
    Bottlenecks,
}

impl Tab {
    fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "profile" => Self::Profile,
            "shards" => Self::Shards,
            "cost" => Self::Cost,
            "ranking" => Self::Ranking,
            "explain" => Self::Explain,
            "bottlenecks" => Self::Bottlenecks,
            _ => return None,
        })
    }
}

pub(super) struct Analysis {
    target: String,
    body: String,
    result: Option<ResultView>,
    explain: Option<Value>,
    tab: Tab,
    simplified: bool,
    shard: usize,
    operation: usize,
    hit: usize,
    routing: String,
    queued_profile: Option<reqwest::Method>,
}

impl Default for Analysis {
    fn default() -> Self {
        Self {
            target: "*".into(),
            body: pretty(&json!({"query":{"match_all":{}}})),
            result: None,
            explain: None,
            tab: Tab::default(),
            simplified: false,
            shard: 0,
            operation: 0,
            hit: 0,
            routing: String::new(),
            queued_profile: None,
        }
    }
}

impl Analysis {
    pub(super) fn queue_profile(&mut self, target: &str, body: &str, method: reqwest::Method) {
        self.target = target.into();
        self.body = body.into();
        self.queued_profile = Some(method);
    }

    pub(super) fn complete(&mut self, result: ResultView) {
        self.result = Some(result);
        self.explain = None;
        self.shard = 0;
        self.operation = 0;
        self.hit = 0;
        self.routing.clear();
        self.tab = Tab::Profile;
    }

    pub(super) fn set_explanation(&mut self, value: Value) {
        self.explain = Some(value);
    }

    pub(super) fn clear_explanation(&mut self) {
        self.explain = None;
    }

    fn show_region(
        &mut self,
        ui: &mut Ui,
        indices: &[&str],
        source: &str,
        region: &Region<'_>,
    ) -> Option<Event> {
        if source == "target" {
            return self.target_ui(ui, indices, region);
        }
        let result = self.result.take();
        let action = match source {
            "profile" => {
                self.panels(ui, result.as_ref(), region);
                None
            }
            "details" => result
                .as_ref()
                .and_then(|result| self.details(ui, result, region)),
            "explanation" if self.tab == Tab::Explain => result
                .as_ref()
                .and_then(|result| card(ui, |ui| self.explain_ui(ui, result, region))),
            _ => None,
        };
        self.result = result;
        action
    }

    fn target_ui(&mut self, ui: &mut Ui, indices: &[&str], region: &Region<'_>) -> Option<Event> {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                super::index_target(ui, &mut self.target, indices.iter().copied(), 210.0);
                let label = region.label("run-profile")?;
                let run = ui
                    .add_enabled_ui(region.enabled, |ui| primary(ui, label))
                    .inner
                    .clicked();
                if !region.enabled || (!run && self.queued_profile.is_none()) {
                    return None;
                }
                let method = self.queued_profile.take().unwrap_or(reqwest::Method::POST);
                region.event(
                    "run-profile",
                    [
                        ("target", self.target.clone()),
                        ("body", self.body.clone()),
                        ("method", method.to_string()),
                    ],
                )
            })
            .inner
        })
    }

    fn panels(&mut self, ui: &mut Ui, result: Option<&ResultView>, region: &Region<'_>) {
        let editor = ui.make_persistent_id("elastic-profile-dsl");
        let shards = result.map_or(&[][..], |result| profile_shards(&result.body));
        if let Some(result) = result {
            card(ui, |ui| result.summary(ui));
        }
        let profile = |this: &mut Self, ui: &mut Ui| {
            let Some(result) = result else { return };
            let operations = shards
                .get(this.shard)
                .map_or_else(Vec::new, profile_operations);
            this.profile(ui, result, shards, &operations);
        };
        if ui.available_width() >= 980.0 && result.is_some() {
            ui.columns(3, |cols| {
                self.dsl(&mut cols[0], editor, region.tabs());
                profile(self, &mut cols[1]);
                self.operation_details(&mut cols[2], shards);
            });
        } else if ui.available_width() >= 680.0 && result.is_some() {
            ui.columns(2, |cols| {
                self.dsl(&mut cols[0], editor, region.tabs());
                profile(self, &mut cols[1]);
            });
            self.operation_details(ui, shards);
        } else {
            self.dsl(ui, editor, region.tabs());
            profile(self, ui);
            if result.is_some() {
                self.operation_details(ui, shards);
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, result: &ResultView, region: &Region<'_>) -> Option<Event> {
        let shards = profile_shards(&result.body);
        let tabs = || {
            region
                .tabs()
                .iter()
                .filter_map(|tab| Some((Tab::from_id(&tab.id)?, &tab.label)))
        };
        if !tabs().any(|(tab, _)| tab == self.tab) {
            self.tab = tabs().next()?.0;
        }
        let shown = TabStrip::new(t!("es.analysis.details"), tabs()).show(ui, &mut self.tab);
        if self.tab == Tab::Explain && region.label("run-explain").is_none() {
            return None;
        }
        tabs::panel(ui, shown.selected, |ui| {
            card(ui, |ui| self.detail(ui, result, shards, region))
        })
    }

    fn dsl(&mut self, ui: &mut Ui, editor: egui::Id, declared: &[neruvik_plugin_api::ui::Tab]) {
        let simplified = t!("es.analysis.simplified");
        let modes = || {
            declared
                .iter()
                .filter_map(|tab| match tab.id.as_str() {
                    "json" => Some((false, tab.label.as_str())),
                    "simplified" => Some((true, tab.label.as_str())),
                    _ => None,
                })
                .chain(
                    declared
                        .is_empty()
                        .then_some([(false, "JSON"), (true, simplified.as_ref())])
                        .into_iter()
                        .flatten(),
                )
        };
        if !modes().any(|(mode, _)| mode == self.simplified) {
            let Some((first, _)) = modes().next() else {
                return;
            };
            self.simplified = first;
        }
        card(ui, |ui| {
            let title = ui
                .horizontal_wrapped(|ui| {
                    let title = ui.label(RichText::new("Query DSL").strong());
                    Segmented::new("Query DSL", modes()).show(ui, &mut self.simplified);
                    title
                })
                .inner;
            if self.simplified {
                match serde_json::from_str::<Value>(&self.body) {
                    Ok(body) => super::show_data(ui, &query_clause(&body)),
                    Err(error) => {
                        Message::error(t!("es.error.query_dsl", error = error)).show(ui);
                    }
                }
            } else {
                ui.add(TextField::new(&mut self.body).id(editor).code().rows(11))
                    .labelled_by(title.id);
            }
        });
    }

    fn profile(
        &mut self,
        ui: &mut Ui,
        result: &ResultView,
        shards: &[Value],
        operations: &[Operation<'_>],
    ) {
        card(ui, |ui| {
            section_title(ui, &t!("es.analysis.plan"));
            ui.label(RichText::new(&result.target).color(pal().muted));
            if shards.is_empty() {
                ui.label(t!("es.analysis.no_profile"));
                return;
            }
            if self.shard_picker(ui, shards) {
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("es-profile-plan")
                .max_height(240.0)
                .show(ui, |ui| {
                    for (i, operation) in operations.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add_space(operation.depth.min(12) as f32 * 12.0);
                            let label =
                                format!("{} · {}", operation.kind(), nanos(operation.time()));
                            if layout::list_item(ui, &label, self.operation == i)
                                .on_hover_text(scalar(&operation.data["description"]))
                                .clicked()
                            {
                                self.operation = i;
                            }
                        });
                    }
                });
        });
    }

    fn operation_details(&self, ui: &mut Ui, shards: &[Value]) {
        card(ui, |ui| {
            section_title(ui, &t!("es.analysis.operation_details"));
            let operations = shards
                .get(self.shard)
                .map_or_else(Vec::new, profile_operations);
            if let Some(operation) = operations.get(self.operation) {
                ui.label(RichText::new(operation.kind()).strong().color(pal().accent));
                ui.add(
                    egui::Label::new(scalar(&operation.data["description"]))
                        .wrap()
                        .selectable(true),
                );
                ui.label(t!("es.analysis.inclusive", time = nanos(operation.time())));
                SectionHeader::new("JSON").fold(ui, "es-operation-json", false, |ui| {
                    copyable_text(ui, "es-profile-operation", &pretty(operation.data));
                });
            } else {
                ui.label(t!("es.analysis.no_profile"));
            }
        });
    }

    fn shard_picker(&mut self, ui: &mut Ui, shards: &[Value]) -> bool {
        let previous = self.shard;
        let options = shards.iter().enumerate();
        let options = options.map(|(at, shard)| (at, scalar(&shard["id"])));
        DropDown::new(t!("es.analysis.shard_choice"), options).show(ui, &mut self.shard);
        if self.shard != previous {
            self.operation = 0;
        }
        self.shard != previous
    }

    fn detail(
        &mut self,
        ui: &mut Ui,
        result: &ResultView,
        shards: &[Value],
        region: &Region<'_>,
    ) -> Option<Event> {
        let operations = shards
            .get(self.shard)
            .map_or_else(Vec::new, profile_operations);
        let selected = operations.get(self.operation);
        match self.tab {
            Tab::Profile => {
                if ui.available_width() >= 920.0 {
                    ui.columns(3, |cols| {
                        profile_cost(&mut cols[0], selected);
                        shard_table(&mut cols[1], shards);
                        ranking(&mut cols[2], hits(&result.body));
                    });
                } else {
                    profile_cost(ui, selected);
                }
                SectionHeader::new(t!("es.json_response")).fold(
                    ui,
                    "es.json_response",
                    false,
                    |ui| {
                        copyable_text(ui, "es-profile-response", &result.raw);
                    },
                );
            }
            Tab::Shards => shard_table(ui, shards),
            Tab::Cost => profile_cost(ui, selected),
            Tab::Ranking => ranking(ui, hits(&result.body)),
            Tab::Explain => return self.explain_ui(ui, result, region),
            Tab::Bottlenecks => bottlenecks(ui, shards, &operations),
        }
        None
    }

    fn explain_ui(
        &mut self,
        ui: &mut Ui,
        result: &ResultView,
        region: &Region<'_>,
    ) -> Option<Event> {
        let hits = hits(&result.body);
        let Some(hit) = hits.get(self.hit) else {
            ui.label(t!("es.search.no_results"));
            return None;
        };
        let old_hit = self.hit;
        let run = ui
            .add_enabled_ui(region.enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let options = hits.iter().enumerate().map(|(at, hit)| {
                        let place = format!("{}/{}", scalar(&hit["_index"]), scalar(&hit["_id"]));
                        (at, place)
                    });
                    DropDown::new(t!("es.analysis.hit"), options)
                        .shown(scalar(&hit["_id"]))
                        .show(ui, &mut self.hit);
                    if self.hit != old_hit {
                        self.routing.clear();
                        self.explain = None;
                    }
                    if ui
                        .add(field(&mut self.routing, &t!("es.analysis.routing"), 150.0))
                        .changed()
                    {
                        self.explain = None;
                    }
                    region
                        .label("run-explain")
                        .is_some_and(|label| primary(ui, label).clicked())
                })
                .inner
            })
            .inner;
        ui.label(t!("es.analysis.explain_scope"));
        if let Some(explain) = &self.explain {
            ui.label(format!("matched: {}", scalar(&explain["matched"])));
            explanation_tree(ui, &explain["explanation"], 0);
            SectionHeader::new("JSON").fold(ui, "es-explanation", false, |ui| {
                copyable_text(ui, "es-explanation-json", &pretty(explain));
            });
        }
        let hit = &hits[self.hit];
        let routing = if self.routing.is_empty() {
            super::document::routing(hit).unwrap_or_default()
        } else {
            &self.routing
        };
        run.then(|| {
            region.event(
                "run-explain",
                [
                    ("index", hit["_index"].as_str().unwrap_or_default().into()),
                    ("id", hit["_id"].as_str().unwrap_or_default().into()),
                    ("body", result.sent.to_string()),
                    ("routing", routing.into()),
                ],
            )
        })
        .flatten()
    }
}

fn profile_shards(body: &Value) -> &[Value] {
    body["profile"]["shards"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

struct Operation<'a> {
    data: &'a Value,
    depth: usize,
}

impl Operation<'_> {
    fn kind(&self) -> &str {
        self.data["type"]
            .as_str()
            .or_else(|| self.data["name"].as_str())
            .unwrap_or("—")
    }

    fn time(&self) -> Option<u64> {
        self.data["time_in_nanos"].as_u64()
    }
}

fn profile_operations(shard: &Value) -> Vec<Operation<'_>> {
    fn visit<'a>(items: &'a Value, depth: usize, operations: &mut Vec<Operation<'a>>) {
        if let Some(items) = items.as_array() {
            for data in items {
                operations.push(Operation { data, depth });
                visit(&data["children"], depth + 1, operations);
            }
        }
    }

    let mut operations = Vec::new();
    if let Some(searches) = shard["searches"].as_array() {
        for search in searches {
            for field in ["query", "collector"] {
                visit(&search[field], 0, &mut operations);
            }
        }
    }
    visit(&shard["aggregations"], 0, &mut operations);
    if shard["fetch"].is_object() {
        operations.push(Operation {
            data: &shard["fetch"],
            depth: 0,
        });
        visit(&shard["fetch"]["children"], 1, &mut operations);
    }
    operations
}

fn nanos(value: Option<u64>) -> String {
    value.map_or_else(
        || "—".into(),
        |value| format!("{:.3} ms", value as f64 / 1_000_000.0),
    )
}

fn max_operation(shard: &Value) -> Option<u64> {
    profile_operations(shard)
        .iter()
        .filter_map(Operation::time)
        .max()
}

fn shard_table(ui: &mut Ui, shards: &[Value]) {
    section_title(ui, &t!("es.indices.shards"));
    if shards.is_empty() {
        ui.label(t!("es.analysis.no_profile"));
        return;
    }
    let columns = [
        TableColumn::new(t!("es.shards.col_shard"), 140.0, 3.0),
        TableColumn::new(t!("es.analysis.longest_operation"), 120.0, 1.0).numbers(),
    ];
    card(ui, |ui| {
        layout::grid(ui, "es-profile-shards", &columns, 0, |body| {
            body.rows(layout::ROW_HEIGHT, shards.len(), |mut row| {
                let shard = &shards[row.index()];
                row.col(|ui| layout::long_cell(ui, &scalar(&shard["id"])));
                row.col(|ui| {
                    table::number(ui, nanos(max_operation(shard)));
                });
            });
        });
    });
}

fn profile_cost(ui: &mut Ui, operation: Option<&Operation<'_>>) {
    if let Some(operation) = operation {
        breakdown(ui, operation);
    } else {
        ui.label(t!("es.analysis.no_profile"));
    }
}

fn breakdown(ui: &mut Ui, operation: &Operation<'_>) {
    section_title(ui, operation.kind());
    let Some(parts) = operation.data["breakdown"].as_object() else {
        ui.label(t!("es.analysis.no_breakdown"));
        return;
    };
    let mut times: Vec<_> = parts
        .iter()
        .filter(|(name, _)| !name.ends_with("_count"))
        .filter_map(|(name, time)| Some((name, time.as_u64()?)))
        .collect();
    times.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
    let columns = [
        TableColumn::new(t!("es.analysis.operation"), 120.0, 3.0),
        TableColumn::new(t!("es.queries.time"), 90.0, 1.0).numbers(),
        TableColumn::new(t!("es.analysis.calls"), 60.0, 1.0).numbers(),
    ];
    card(ui, |ui| {
        layout::grid(ui, "es-profile-cost", &columns, 0, |body| {
            body.rows(layout::ROW_HEIGHT, times.len(), |mut row| {
                let (name, time) = times[row.index()];
                let calls = parts.get(&format!("{name}_count")).unwrap_or(&Value::Null);
                row.col(|ui| layout::long_cell(ui, name));
                for value in [nanos(Some(time)), scalar(calls)] {
                    row.col(|ui| {
                        table::number(ui, value);
                    });
                }
            });
        });
    });
}

fn ranking(ui: &mut Ui, hits: &[Value]) {
    section_title(ui, &t!("es.analysis.ranking"));
    if hits.is_empty() {
        ui.label(t!("es.search.no_results"));
        return;
    }
    let columns = [
        TableColumn::new("#", 30.0, 0.0).numbers(),
        TableColumn::new("_id", 90.0, 1.0),
        TableColumn::new("_index", 90.0, 1.0),
        TableColumn::new("_score", 70.0, 0.0).numbers(),
    ];
    card(ui, |ui| {
        layout::grid(
            ui,
            "es-profile-ranks",
            &columns,
            hits.len().min(9),
            |body| {
                body.rows(layout::ROW_HEIGHT, hits.len(), |mut row| {
                    let index = row.index();
                    let hit = &hits[index];
                    row.col(|ui| {
                        table::number(ui, (index + 1).to_string());
                    });
                    for key in ["_id", "_index"] {
                        row.col(|ui| layout::long_cell(ui, &scalar(&hit[key])));
                    }
                    row.col(|ui| {
                        table::number(ui, scalar(&hit["_score"]));
                    });
                });
            },
        );
    });
}

#[expect(
    clippy::disallowed_methods,
    reason = "a tree of data, not sections of a panel"
)]
fn explanation_tree(ui: &mut Ui, value: &Value, depth: usize) {
    if value.is_null() || depth >= 32 {
        return;
    }
    let label = format!(
        "{} · {}",
        scalar(&value["value"]),
        scalar(&value["description"])
    );
    if let Some(details) = value["details"]
        .as_array()
        .filter(|details| !details.is_empty())
    {
        egui::CollapsingHeader::new(label)
            .id_salt(ui.next_auto_id())
            .default_open(depth == 0)
            .show(ui, |ui| {
                for child in details {
                    explanation_tree(ui, child, depth + 1);
                }
            });
    } else {
        ui.label(label);
    }
}

fn bottlenecks(ui: &mut Ui, shards: &[Value], operations: &[Operation<'_>]) {
    if let Some((shard, time)) = shards
        .iter()
        .filter_map(|shard| max_operation(shard).map(|time| (shard, time)))
        .max_by_key(|(_, time)| *time)
    {
        ui.label(t!(
            "es.analysis.slowest_shard",
            shard = scalar(&shard["id"]),
            time = nanos(Some(time))
        ));
    } else {
        ui.label(t!("es.analysis.no_profile"));
    }
    if let Some((operation, time)) = operations
        .iter()
        .filter_map(|op| op.time().map(|time| (op, time)))
        .max_by_key(|(_, time)| *time)
    {
        ui.label(t!(
            "es.analysis.slowest_operation",
            operation = operation.kind(),
            time = nanos(Some(time))
        ));
    }
    ui.label(RichText::new(t!("es.analysis.timing_scope")).color(pal().muted));
}

impl App {
    pub(super) fn elastic_analysis_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let indices: Vec<_> = panel.dashboard.index_names().collect();
        let client = self.elastic_host.client();
        let status = self.elastic_host.status();
        let action = panel.analysis_view.show_regions(
            ui,
            &client,
            &status,
            panel.job.is_some(),
            |ui, source, region| panel.analysis.show_region(ui, &indices, source, region),
        );
        self.apply_workspace_action(ctx, action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use neruvik_plugin_api::{
        elastic::{ANALYSIS_VIEW, WorkspaceAction, WorkspaceRequest},
        ui::{Action, Event, Mount},
    };

    #[test]
    fn query_editor_keeps_focus_and_selection_when_its_layout_changes() {
        use egui::text::{CCursor, CCursorRange};
        use neruvik_plugin_api::ui::Tab as DeclaredTab;

        let ctx = Context::default();
        let mut analysis = Analysis::default();
        let editor = egui::Id::unique("analysis-query-test");
        let json = DeclaredTab {
            id: "json".into(),
            label: "JSON".into(),
        };
        let simplified = DeclaredTab {
            id: "simplified".into(),
            label: "Simplified".into(),
        };
        ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            analysis.dsl(ui, editor, &[json.clone(), simplified.clone()]);
        });
        ctx.memory_mut(|memory| memory.request_focus(editor));
        let selected = CCursorRange::two(CCursor::new(1), CCursor::new(6));
        let mut state = egui::TextEdit::load_state(&ctx, editor).unwrap_or_default();
        state.cursor.set_char_range(Some(selected));
        state.store(&ctx, editor);
        ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            ui.columns(2, |cols| {
                analysis.dsl(&mut cols[1], editor, &[simplified.clone(), json.clone()]);
            });
        });
        assert!(ctx.memory(|memory| memory.has_focus(editor)));
        assert_eq!(
            egui::TextEdit::load_state(&ctx, editor).and_then(|state| state.cursor.char_range()),
            Some(selected)
        );
    }

    fn analysis_request(
        client: &crate::elasticsearch::Client,
        revision: u64,
        action: &str,
        fields: &[(&str, &str)],
    ) -> Result<WorkspaceRequest, String> {
        let event = Event {
            view: ANALYSIS_VIEW.into(),
            revision,
            action: action.into(),
            fields: fields
                .iter()
                .map(|(key, value)| ((*key).into(), (*value).into()))
                .collect(),
        };
        let patch = client
            .view_event(&event, "en")
            .map_err(crate::elasticsearch::plugin_error)?;
        match patch.action {
            Some(Action::ElasticsearchWorkspace {
                action: WorkspaceAction::Profile { request } | WorkspaceAction::Explain { request },
            }) => Ok(request),
            _ => Err("expected an analysis request".into()),
        }
    }

    #[test]
    #[ignore = "requires an isolated unauthenticated Elasticsearch cluster"]
    fn real_cluster_profiles_and_explains_a_document() -> Result<(), String> {
        use crate::elasticsearch::{self, Config};
        use reqwest::Method;

        let config = Config {
            url: std::env::var("NERUVIK_TEST_ELASTICSEARCH_URL")
                .map_err(|error| error.to_string())?,
            ..Config::default()
        };
        let host = elasticsearch::test_host();
        let client = host.client();
        let view = client
            .mount_view(&Mount {
                view: ANALYSIS_VIEW.into(),
                locale: "en".into(),
            })
            .map_err(elasticsearch::plugin_error)?;
        let request = |method, path: &str, body: &str| {
            let response =
                elasticsearch::request_with_headers(&client, &config, None, &method, path, body)?;
            if response.success() {
                Ok(response)
            } else {
                Err(format!("HTTP {}: {}", response.code, response.body))
            }
        };
        let index = format!("neruvik-profile-test-{}", std::process::id());
        request(Method::PUT, &format!("/{index}"), "{}")?;
        let verified = (|| {
            request(
                Method::PUT,
                &format!("/{index}/_create/sample?refresh=true"),
                r#"{"title":"Elasticsearch"}"#,
            )?;
            let profile = analysis_request(
                &client,
                view.revision,
                "run-profile",
                &[
                    ("target", &index),
                    ("body", r#"{"query":{"match":{"title":"Elasticsearch"}}}"#),
                ],
            )?;
            let response = request(Method::POST, &profile.path, &profile.body)?;
            assert!(
                response
                    .headers
                    .iter()
                    .any(|(name, _)| name == "content-type")
            );
            let body: Value =
                serde_json::from_str(&response.body).map_err(|error| error.to_string())?;
            assert_eq!(hits(&body)[0]["_id"], "sample");
            let shards = profile_shards(&body);
            assert!(shards.iter().any(|shard| max_operation(shard).is_some()));
            let explain = analysis_request(
                &client,
                view.revision,
                "run-explain",
                &[("index", &index), ("id", "sample"), ("body", &profile.body)],
            )?;
            let response = request(Method::POST, &explain.path, &explain.body)?;
            let explanation: Value =
                serde_json::from_str(&response.body).map_err(|error| error.to_string())?;
            assert_eq!(explanation["matched"], true);
            assert!(explanation["explanation"]["value"].is_number());
            Ok(())
        })();
        let cleanup = request(Method::DELETE, &format!("/{index}"), "");
        verified.and(cleanup.map(|_| ()))
    }

    #[test]
    fn profile_uses_inclusive_time_without_summing_nested_operations() {
        let shard = json!({"searches":[{"query":[{"type":"BooleanQuery","time_in_nanos":1000,
            "children":[{"type":"TermQuery","time_in_nanos":800}]}]}],
            "aggregations":[{"type":"TermsAggregator","time_in_nanos":1500}]});
        let operations = profile_operations(&shard);
        assert_eq!(operations.len(), 3);
        assert_eq!(operations[1].depth, 1);
        assert_eq!(max_operation(&shard), Some(1500));
    }
}
