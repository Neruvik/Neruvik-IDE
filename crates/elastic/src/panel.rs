use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_api::elastic::parse_query;
use neruvik_plugin_sdk::{Action, Control, ControlKind, Event, Panel, Patch, View};

pub(super) const REST_VIEW: &str = "elastic.rest";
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
    if event.view != REST_VIEW || event.revision != REVISION {
        return Err("The Elasticsearch panel needs a fresh snapshot".into());
    }
    let field = |id| event.fields.get(id).map_or("", String::as_str);
    let query = format!(
        "{} {}\n{}",
        field("method"),
        field("path").trim(),
        field("body")
    );
    parse_query(&query)?;
    let action = match event.action.as_str() {
        "run" => Action::ElasticsearchRequest { query },
        "save-query" => Action::SaveElasticsearchQuery {
            name: field("name").trim().into(),
            query,
        },
        _ => return Err("Unknown Elasticsearch panel action".into()),
    };
    Ok(Patch {
        view: event.view,
        base_revision: event.revision,
        replacement: None,
        action: Some(action),
    })
}
