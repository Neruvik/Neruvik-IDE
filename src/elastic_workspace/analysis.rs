use super::queries::{ResultView, hits, pretty, profile_call, query_clause, scalar};
use super::{
    App, Call, card, concrete_index, copyable_text, encode_segment, field, primary, section_title,
    table,
};
use crate::pal;
use egui::{Context, RichText, Ui};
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
        }
    }
}

impl Analysis {
    pub(super) fn set_search(&mut self, target: &str, body: &str) {
        self.target = target.into();
        self.body = body.into();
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

    fn show(&mut self, ui: &mut Ui, indices: &[&str]) -> Option<Result<Call, String>> {
        let run = card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                super::index_target(
                    ui,
                    "es-analysis-target",
                    &mut self.target,
                    indices.iter().copied(),
                    210.0,
                );
                primary(ui, &t!("es.queries.profile")).clicked()
            })
            .inner
        });
        let result = self.result.take();
        let action = self.panels(ui, result.as_ref());
        self.result = result;
        if run {
            Some(profile_call(&self.target, &self.body))
        } else {
            action
        }
    }

    fn panels(&mut self, ui: &mut Ui, result: Option<&ResultView>) -> Option<Result<Call, String>> {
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
                self.dsl(&mut cols[0]);
                profile(self, &mut cols[1]);
                self.operation_details(&mut cols[2], shards);
            });
        } else if ui.available_width() >= 680.0 && result.is_some() {
            ui.columns(2, |cols| {
                self.dsl(&mut cols[0]);
                profile(self, &mut cols[1]);
            });
            self.operation_details(ui, shards);
        } else {
            self.dsl(ui);
            profile(self, ui);
            if result.is_some() {
                self.operation_details(ui, shards);
            }
        }
        let result = result?;
        ui.horizontal_wrapped(|ui| {
            for (tab, label) in [
                (Tab::Profile, t!("es.analysis.profile")),
                (Tab::Shards, t!("es.indices.shards")),
                (Tab::Cost, t!("es.analysis.cost")),
                (Tab::Ranking, t!("es.analysis.ranking")),
                (Tab::Explain, t!("es.analysis.explain")),
                (Tab::Bottlenecks, t!("es.analysis.bottlenecks")),
            ] {
                ui.selectable_value(&mut self.tab, tab, label);
            }
        });
        card(ui, |ui| self.detail(ui, result, shards))
    }

    fn dsl(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                section_title(ui, "Query DSL");
                ui.selectable_value(&mut self.simplified, false, "JSON");
                ui.selectable_value(&mut self.simplified, true, t!("es.analysis.simplified"));
            });
            if self.simplified {
                match serde_json::from_str::<Value>(&self.body) {
                    Ok(body) => super::show_data(ui, &query_clause(&body)),
                    Err(error) => {
                        ui.colored_label(pal().error, t!("es.error.query_dsl", error = error));
                    }
                }
            } else {
                ui.add(
                    crate::theme::textarea(&mut self.body)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(11)
                        .desired_width(f32::INFINITY),
                );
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
                            ui.selectable_value(
                                &mut self.operation,
                                i,
                                format!("{} · {}", operation.kind(), nanos(operation.time())),
                            )
                            .on_hover_text(scalar(&operation.data["description"]));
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
                egui::CollapsingHeader::new("JSON")
                    .id_salt("es-operation-json")
                    .show(ui, |ui| {
                        copyable_text(ui, "es-profile-operation", &pretty(operation.data));
                    });
            } else {
                ui.label(t!("es.analysis.no_profile"));
            }
        });
    }

    fn shard_picker(&mut self, ui: &mut Ui, shards: &[Value]) -> bool {
        let previous = self.shard;
        egui::ComboBox::from_id_salt("es-analysis-shard")
            .selected_text(scalar(&shards[self.shard]["id"]))
            .show_ui(ui, |ui| {
                for (i, shard) in shards.iter().enumerate() {
                    ui.selectable_value(&mut self.shard, i, scalar(&shard["id"]));
                }
            });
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
    ) -> Option<Result<Call, String>> {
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
                egui::CollapsingHeader::new(t!("es.json_response")).show(ui, |ui| {
                    copyable_text(ui, "es-profile-response", &result.raw);
                });
            }
            Tab::Shards => shard_table(ui, shards),
            Tab::Cost => profile_cost(ui, selected),
            Tab::Ranking => ranking(ui, hits(&result.body)),
            Tab::Explain => return self.explain_ui(ui, result),
            Tab::Bottlenecks => bottlenecks(ui, shards, &operations),
        }
        None
    }

    fn explain_ui(&mut self, ui: &mut Ui, result: &ResultView) -> Option<Result<Call, String>> {
        let hits = hits(&result.body);
        let Some(hit) = hits.get(self.hit) else {
            ui.label(t!("es.search.no_results"));
            return None;
        };
        let old_hit = self.hit;
        let run = ui
            .horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("es-explain-hit")
                    .selected_text(scalar(&hit["_id"]))
                    .show_ui(ui, |ui| {
                        for (i, hit) in hits.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.hit,
                                i,
                                format!("{}/{}", scalar(&hit["_index"]), scalar(&hit["_id"])),
                            );
                        }
                    });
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
                primary(ui, &t!("es.analysis.explain")).clicked()
            })
            .inner;
        ui.label(t!("es.analysis.explain_scope"));
        if let Some(explain) = &self.explain {
            ui.label(format!("matched: {}", scalar(&explain["matched"])));
            explanation_tree(ui, &explain["explanation"], 0);
            egui::CollapsingHeader::new("JSON").show(ui, |ui| {
                copyable_text(ui, "es-explanation-json", &pretty(explain));
            });
        }
        run.then(|| explain_call(&hits[self.hit], &result.sent, &self.routing))
    }
}

fn explain_call(hit: &Value, sent: &Value, routing: &str) -> Result<Call, String> {
    if sent.get("query").is_none()
        && ["knn", "retriever", "rank"]
            .iter()
            .any(|key| sent.get(key).is_some())
    {
        return Err(t!("es.analysis.no_query_clause").into_owned());
    }
    let index = hit["_index"].as_str().filter(|index| concrete_index(index));
    let id = hit["_id"].as_str().filter(|id| !id.is_empty());
    let Some((index, id)) = index.zip(id) else {
        return Err(t!("es.analysis.no_document").into_owned());
    };
    let mut path = format!("/{}/_explain/{}", encode_segment(index), encode_segment(id));
    let routing = if routing.is_empty() {
        super::document::routing(hit).unwrap_or_default()
    } else {
        routing
    };
    if !routing.is_empty() {
        path.push_str("?routing=");
        path.push_str(&encode_segment(routing));
    }
    Ok((
        reqwest::Method::POST,
        path,
        pretty(&json!({"query":query_clause(sent)})),
        "explain",
    ))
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
    table(
        ui,
        "es-profile-shards",
        &[
            t!("es.shards.col_shard"),
            t!("es.analysis.longest_operation"),
        ],
        |ui| {
            for shard in shards {
                ui.label(scalar(&shard["id"]));
                ui.label(nanos(max_operation(shard)));
                ui.end_row();
            }
        },
    );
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
    table(
        ui,
        "es-profile-cost",
        &[
            t!("es.analysis.operation"),
            t!("es.queries.time"),
            t!("es.analysis.calls"),
        ],
        |ui| {
            for (name, time) in times {
                ui.label(name);
                ui.label(nanos(Some(time)));
                ui.label(scalar(
                    parts.get(&format!("{name}_count")).unwrap_or(&Value::Null),
                ));
                ui.end_row();
            }
        },
    );
}

fn ranking(ui: &mut Ui, hits: &[Value]) {
    section_title(ui, &t!("es.analysis.ranking"));
    if hits.is_empty() {
        ui.label(t!("es.search.no_results"));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("es-profile-ranking")
        .max_height(300.0)
        .show(ui, |ui| {
            table(
                ui,
                "es-profile-ranks",
                &["#", "_id", "_index", "_score"],
                |ui| {
                    for (i, hit) in hits.iter().enumerate() {
                        ui.label((i + 1).to_string());
                        for key in ["_id", "_index", "_score"] {
                            ui.label(scalar(&hit[key]));
                        }
                        ui.end_row();
                    }
                },
            );
        });
}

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
        let call = ui
            .add_enabled_ui(panel.job.is_none(), |ui| panel.analysis.show(ui, &indices))
            .inner;
        if let Some(call) = call {
            match call {
                Ok(call) if call.3 == "profile" => self.run_elastic_query(ctx, call),
                Ok((method, path, body, mode)) => {
                    self.elastic_workspace.analysis.explain = None;
                    self.elastic_workspace_request(ctx, method, path, body, mode);
                }
                Err(error) => self.elastic_workspace.status = error,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiling_keeps_search_options_and_explains_the_concrete_hit() -> Result<(), String> {
        let call = profile_call("logs-*", r#"{"query":{"term":{"status":"ok"}},"size":4}"#)?;
        assert_eq!(call.1, "/logs-*/_search");
        let body: Value = serde_json::from_str(&call.2).expect("profile body is JSON");
        assert_eq!(body["size"], 4);
        assert_eq!(body["profile"], true);
        let hit = json!({"_index":"logs-2026","_id":"a/b","_routing":"tenant one"});
        let explain = explain_call(&hit, &body, "")?;
        assert_eq!(explain.1, "/logs-2026/_explain/a%2Fb?routing=tenant%20one");
        assert_eq!(
            serde_json::from_str::<Value>(&explain.2).unwrap(),
            json!({"query":{"term":{"status":"ok"}}})
        );
        Ok(())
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
            let profile = profile_call(&index, r#"{"query":{"match":{"title":"Elasticsearch"}}}"#)?;
            let response = request(profile.0, &profile.1, &profile.2)?;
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
            let sent = serde_json::from_str(&profile.2).map_err(|error| error.to_string())?;
            let explain = explain_call(&hits(&body)[0], &sent, "")?;
            let response = request(explain.0, &explain.1, &explain.2)?;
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
