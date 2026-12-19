use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_api::elastic::{
    DIAGNOSTICS_VIEW, Diagnostic, NAVIGATION_VIEW, Page, REST_VIEW, parse_query,
};
use neruvik_plugin_sdk::{Action, Control, ControlKind, Event, Panel, Patch, View};

const REVISION: u64 = 1;

pub(super) fn rest(locale: &str) -> View {
    Panel::new(REST_VIEW, REVISION)
        .section(
            "request",
            label(locale, "es_rest.request"),
            vec![
                Control {
                    id: "method".into(),
                    kind: ControlKind::Select {
                        options: ["GET", "POST", "PUT", "DELETE", "HEAD"]
                            .map(String::from)
                            .into(),
                        initial: "GET".into(),
                    },
                },
                text("path", "/_cluster/health", 1, "/_cluster/health"),
                button("run", &label(locale, "es_rest.run")),
                text("body", &label(locale, "es_rest.body"), 5, ""),
            ],
        )
        .section(
            "save",
            "",
            vec![
                text("name", &label(locale, "es_rest.query_name"), 1, ""),
                button("save-query", &label(locale, "es_rest.save_es")),
            ],
        )
        .output("json", "JSON", "body")
        .output("curl", "cURL", "curl")
        .output("headers", label(locale, "es_rest.headers"), "headers")
        .build()
}

const DIAGNOSTICS: [(Diagnostic, &str, &str, &str); 4] = [
    (
        Diagnostic::Pending,
        "pending",
        "es.diagnostics.pending",
        "/_cluster/pending_tasks",
    ),
    (
        Diagnostic::Running,
        "tasks",
        "es.diagnostics.tasks",
        "/_tasks?detailed=true",
    ),
    (
        Diagnostic::Recovery,
        "recovery",
        "es.diagnostics.recovery",
        "/_recovery?active_only=true",
    ),
    (
        Diagnostic::Allocation,
        "allocation",
        "es.diagnostics.allocation",
        "/_cluster/allocation/explain",
    ),
];

const NAVIGATION: [(Page, &str); 7] = [
    (Page::Overview, "es.nav.overview"),
    (Page::Indices, "es.page.indices"),
    (Page::Documents, "es.page.documents"),
    (Page::Queries, "es.page.queries"),
    (Page::Analysis, "es.page.analysis"),
    (Page::Rest, "REST"),
    (Page::Settings, "es.nav.connection"),
];

pub(super) fn mount(view: &str, locale: &str) -> Option<View> {
    match view {
        REST_VIEW => Some(rest(locale)),
        DIAGNOSTICS_VIEW => Some(
            Panel::new(view, REVISION)
                .section(
                    "diagnostics",
                    label(locale, "es.diagnostics.hint"),
                    DIAGNOSTICS
                        .iter()
                        .map(|&(_, id, title, _)| button(id, &label(locale, title)))
                        .collect(),
                )
                .build(),
        ),
        NAVIGATION_VIEW => Some(
            Panel::new(view, REVISION)
                .section(
                    "pages",
                    "",
                    NAVIGATION
                        .iter()
                        .map(|&(page, title)| button(page.id(), &label(locale, title)))
                        .collect(),
                )
                .build(),
        ),
        _ => None,
    }
}

pub(super) fn contributes(view: &str) -> bool {
    matches!(view, REST_VIEW | DIAGNOSTICS_VIEW | NAVIGATION_VIEW)
}

fn label(locale: &str, key: &'static str) -> std::borrow::Cow<'static, str> {
    _rust_i18n_try_translate(locale, key).unwrap_or(std::borrow::Cow::Borrowed(key))
}

fn text(id: &str, hint: &str, rows: u8, initial: &str) -> Control {
    Control {
        id: id.into(),
        kind: ControlKind::Text {
            hint: hint.into(),
            rows,
            initial: initial.into(),
        },
    }
}

fn button(id: &str, label: &str) -> Control {
    Control {
        id: id.into(),
        kind: ControlKind::Button {
            label: label.into(),
        },
    }
}

pub(super) fn event(event: Event) -> Result<Patch, String> {
    if event.revision != REVISION || !contributes(&event.view) {
        return Err("The Elasticsearch panel needs a fresh snapshot".into());
    }
    let action = match event.view.as_str() {
        REST_VIEW => rest_action(&event)?,
        DIAGNOSTICS_VIEW => {
            let &(diagnostic, _, _, path) = DIAGNOSTICS
                .iter()
                .find(|row| row.1 == event.action)
                .ok_or("Unknown diagnostics action")?;
            Action::ElasticsearchDiagnostic {
                diagnostic,
                path: path.into(),
            }
        }
        NAVIGATION_VIEW => {
            let &(page, _) = NAVIGATION
                .iter()
                .find(|(page, _)| page.id() == event.action)
                .ok_or("Unknown Elasticsearch page")?;
            Action::OpenElasticsearchPage { page }
        }
        _ => return Err("Unknown Elasticsearch panel".into()),
    };
    Ok(Patch {
        view: event.view,
        base_revision: event.revision,
        replacement: None,
        action: Some(action),
    })
}

fn rest_action(event: &Event) -> Result<Action, String> {
    let field = |id| event.fields.get(id).map_or("", String::as_str);
    let query = format!(
        "{} {}\n{}",
        field("method"),
        field("path").trim(),
        field("body")
    );
    parse_query(&query)?;
    Ok(match event.action.as_str() {
        "run" => Action::ElasticsearchRequest { query },
        "save-query" => Action::SaveElasticsearchQuery {
            name: field("name").trim().into(),
            query,
        },
        _ => return Err("Unknown Elasticsearch panel action".into()),
    })
}
