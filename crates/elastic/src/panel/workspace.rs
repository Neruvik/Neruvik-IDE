use super::{button, label};
use neruvik_plugin_api::elastic::{
    ANALYSIS_VIEW, INDICES_PATH, INDICES_VIEW, OVERVIEW_VIEW, OverviewPlan, Page, WorkspaceAction,
    WorkspaceRequest, concrete_index, encode_segment, valid_search_target,
};
use neruvik_plugin_sdk::{Action, Control, ControlKind, Event, Panel, Tab, View};
use serde_json::{Map, Value, json};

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

pub(crate) fn overview_plan() -> OverviewPlan {
    OverviewPlan {
        health: HEALTH_PATH.into(),
        indices: INDICES_PATH.into(),
        shards: SHARDS_PATH.into(),
        version: "/?filter_path=version.number".into(),
        stats: STATS_PATH.into(),
        stats_without_shards: STATS_FALLBACK.into(),
    }
}

pub(super) fn mount(view: &str, locale: &str) -> Option<View> {
    let buttons = |entries: &[(&str, &'static str)]| -> Vec<Control> {
        entries
            .iter()
            .map(|&(id, key)| button(id, &label(locale, key)))
            .collect()
    };
    let panel = Panel::new(view, 1);
    Some(match view {
        OVERVIEW_VIEW => overview(panel, locale),
        INDICES_VIEW => panel
            .region("metrics", vec![])
            .region(
                "browser",
                [tabs(
                    "index-detail-tabs",
                    locale,
                    &[
                        ("mapping", "es.indices.mapping"),
                        ("settings", "es.indices.settings"),
                        ("shards", "es.indices.shards"),
                    ],
                )]
                .into_iter()
                .chain(buttons(&[
                    ("load-indices", "es.indices.refresh"),
                    ("inspect", "es.indices.inspect"),
                    ("documents", "es.indices.show_documents"),
                    ("manage", "es.indices.operations"),
                ]))
                .collect(),
            )
            .region(
                "create",
                buttons(&[
                    ("create-index", "es.indices.create"),
                    ("inspect-name", "es.indices.inspect"),
                ]),
            )
            .region(
                "operations",
                buttons(&[
                    ("refresh-index", "es.indices.refresh_index"),
                    ("open-index", "common.open"),
                    ("close-index", "common.close"),
                    ("delete-index", "es.indices.delete"),
                    ("add-alias", "es.indices.add_alias"),
                    ("remove-alias", "es.indices.remove_alias"),
                ]),
            )
            .build(),
        ANALYSIS_VIEW => panel
            .region("target", buttons(&[("run-profile", "es.queries.profile")]))
            .region(
                "profile",
                vec![tabs(
                    "profile-query-tabs",
                    locale,
                    &[("json", "JSON"), ("simplified", "es.analysis.simplified")],
                )],
            )
            .region(
                "details",
                vec![tabs(
                    "analysis-tabs",
                    locale,
                    &[
                        ("profile", "es.analysis.profile"),
                        ("shards", "es.indices.shards"),
                        ("cost", "es.analysis.cost"),
                        ("ranking", "es.analysis.ranking"),
                        ("explain", "es.analysis.explain"),
                        ("bottlenecks", "es.analysis.bottlenecks"),
                    ],
                )],
            )
            .region(
                "explanation",
                buttons(&[("run-explain", "es.analysis.run_explain")]),
            )
            .build(),
        _ => return None,
    })
}

fn overview(panel: Panel, locale: &str) -> View {
    panel
        .region(
            "heading",
            vec![
                button("refresh", &label(locale, "es_dashboard.refresh")),
                button("diagnostics", &label(locale, "es.nav.diagnostics")),
            ],
        )
        .region("health", vec![])
        .region(
            "inventory",
            vec![
                button("indices", &label(locale, "es_dashboard.all_indices")),
                button("select-index", &label(locale, "es.indices.inspect")),
            ],
        )
        .region("trends", vec![])
        .region(
            "shards",
            vec![tabs(
                "shard-tabs",
                locale,
                &[
                    ("matrix", "es_dashboard.matrix"),
                    ("list", "es_dashboard.list"),
                    ("nodes", "es_dashboard.nodes"),
                ],
            )],
        )
        .region(
            "response",
            vec![tabs(
                "response-tabs",
                locale,
                &[("json", "JSON"), ("curl", "cURL")],
            )],
        )
        .build()
}

fn tabs(id: &str, locale: &str, entries: &[(&str, &'static str)]) -> Control {
    Control {
        id: id.into(),
        kind: ControlKind::Tabs {
            tabs: entries
                .iter()
                .map(|&(id, key)| Tab {
                    id: id.into(),
                    label: label(locale, key).into_owned(),
                })
                .collect(),
        },
    }
}

pub(super) fn event(event: &Event, locale: &str) -> Result<Action, String> {
    let field = |key| event.fields.get(key).map_or("", String::as_str);
    let index = || {
        let name = field("index");
        concrete_index(name)
            .then_some(name)
            .ok_or("Select a concrete Elasticsearch index")
    };
    let action = match (event.view.as_str(), event.action.as_str()) {
        (OVERVIEW_VIEW, "refresh") => WorkspaceAction::RefreshOverview,
        (OVERVIEW_VIEW, "diagnostics") => {
            return Ok(Action::OpenElasticsearchPage {
                page: Page::Diagnostics,
            });
        }
        (OVERVIEW_VIEW, "indices") => {
            return Ok(Action::OpenElasticsearchPage {
                page: Page::Indices,
            });
        }
        (OVERVIEW_VIEW, "select-index") => WorkspaceAction::SelectIndex {
            name: index()?.into(),
        },
        (INDICES_VIEW, "load-indices") => WorkspaceAction::LoadIndices {
            request: request("GET", INDICES_PATH.into(), String::new()),
            metadata: "/_resolve/index/*?expand_wildcards=all".into(),
            health: HEALTH_PATH.into(),
        },
        (INDICES_VIEW, "inspect" | "inspect-name") => {
            let name = index()?;
            let segment = encode_segment(name);
            WorkspaceAction::InspectIndex {
                name: name.into(),
                request: request(
                    "GET",
                    format!("/{segment}?include_defaults=true"),
                    String::new(),
                ),
                shards: format!(
                    "/_cat/shards/{segment}?format=json&h=index,shard,prirep,state,node,ip"
                ),
            }
        }
        (INDICES_VIEW, "documents") => WorkspaceAction::ShowDocuments,
        (INDICES_VIEW, "manage") => WorkspaceAction::ManageIndex {
            name: index()?.into(),
        },
        (INDICES_VIEW, operation) => WorkspaceAction::ChangeIndex {
            request: index_request(operation, index()?, field("alias"))?,
        },
        (ANALYSIS_VIEW, "run-profile") => WorkspaceAction::Profile {
            request: profile(field("target"), field("body"), field("method"), locale)?,
        },
        (ANALYSIS_VIEW, "run-explain") => WorkspaceAction::Explain {
            request: explain(
                field("index"),
                field("id"),
                field("body"),
                field("routing"),
                locale,
            )?,
        },
        _ => return Err("Unknown Elasticsearch workspace action".into()),
    };
    Ok(Action::ElasticsearchWorkspace { action })
}

fn index_request(operation: &str, name: &str, alias: &str) -> Result<WorkspaceRequest, String> {
    let path = format!("/{}", encode_segment(name));
    let empty = String::new;
    Ok(match operation {
        "create-index" => request("PUT", path, "{}".into()),
        "refresh-index" => request("POST", format!("{path}/_refresh"), empty()),
        "open-index" => request("POST", format!("{path}/_open"), empty()),
        "close-index" => request("POST", format!("{path}/_close"), empty()),
        "delete-index" => request("DELETE", path, empty()),
        "add-alias" | "remove-alias" if concrete_index(alias) => {
            let verb = if operation == "add-alias" {
                "add"
            } else {
                "remove"
            };
            request(
                "POST",
                "/_aliases".into(),
                json!({
                    "actions": [{ (verb): {"index": name, "alias": alias} }]
                })
                .to_string(),
            )
        }
        _ => return Err("Unknown index operation or invalid alias".into()),
    })
}

fn profile(
    target: &str,
    body: &str,
    method: &str,
    locale: &str,
) -> Result<WorkspaceRequest, String> {
    let method = match method {
        "GET" => "GET",
        "" | "POST" => "POST",
        _ => return Err("Unsupported Elasticsearch profile method".into()),
    };
    let target = target.trim();
    if !valid_search_target(target) {
        return Err(rust_i18n::t!("es.error.search_target", locale = locale).into_owned());
    }
    let mut body: Map<String, Value> = if body.trim().is_empty() {
        Map::new()
    } else {
        serde_json::from_str(body).map_err(|error| {
            rust_i18n::t!("es.error.query_dsl", locale = locale, error = error).into_owned()
        })?
    };
    body.insert("profile".into(), Value::Bool(true));
    let body = Value::Object(body);
    Ok(request(method, format!("/{target}/_search"), pretty(&body)))
}

fn explain(
    index: &str,
    id: &str,
    body: &str,
    routing: &str,
    locale: &str,
) -> Result<WorkspaceRequest, String> {
    let sent: Map<String, Value> = serde_json::from_str(body).map_err(|error| {
        rust_i18n::t!("es.error.query_dsl", locale = locale, error = error).into_owned()
    })?;
    if sent.get("query").is_none()
        && ["knn", "retriever", "rank"]
            .iter()
            .any(|key| sent.contains_key(*key))
    {
        return Err(rust_i18n::t!("es.analysis.no_query_clause", locale = locale).into_owned());
    }
    if !concrete_index(index) || id.is_empty() {
        return Err(rust_i18n::t!("es.analysis.no_document", locale = locale).into_owned());
    }
    let mut path = format!("/{}/_explain/{}", encode_segment(index), encode_segment(id));
    if !routing.is_empty() {
        path.push_str("?routing=");
        path.push_str(&encode_segment(routing));
    }
    let query = sent
        .get("query")
        .cloned()
        .unwrap_or_else(|| json!({"match_all": {}}));
    Ok(request("POST", path, pretty(&json!({"query": query}))))
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn request(method: &str, path: String, body: String) -> WorkspaceRequest {
    WorkspaceRequest {
        method: method.into(),
        path,
        body,
    }
}
