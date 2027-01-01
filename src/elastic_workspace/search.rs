//! Searching documents: the search bar, the request it builds and the list of hits.

use super::layout::{self, TableColumn};
use super::{
    App, Call, Context, DocumentEdit, Panel, Ui, Value, card, field, index_target, json, primary,
    queries, section_title,
};
use crate::button::{ActionButton, IconButton};
use crate::checkbox::Checkbox;
use crate::drop_down::DropDown;
use crate::empty_state::EmptyState;
use crate::section::SectionHeader;
use crate::segmented::Segmented;
use crate::table;
use crate::text_field::TextField;
use crate::ui::menu_icons::MenuIcon;
use neruvik_plugin_api::elastic::{Page, concrete_index, valid_search_target};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SearchSource {
    Full,
    Filtered,
}

enum SearchAction {
    Run(usize),
    OpenRest,
}

impl App {
    pub(super) fn elastic_documents_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let split = ui.available_width() >= 920.0;
        if !split
            && (self.elastic_workspace.document_preview.is_some()
                || self.elastic_workspace.document_edit.is_some())
        {
            self.elastic_document_detail_ui(ui, ctx, false);
            return;
        }
        let panel = &mut self.elastic_workspace;
        let hits_data = std::mem::take(&mut panel.data);
        let hits = queries::hits(&hits_data);
        let busy = panel.job.is_some();
        let search = ui
            .add_enabled_ui(!busy, |ui| card(ui, |ui| panel.search_bar(ui, hits)))
            .inner;
        if split {
            ui.columns(2, |cols| {
                cols[0].add_enabled_ui(!busy, |ui| {
                    self.elastic_workspace.search_results(ui, &hits_data, hits);
                });
                if self.elastic_workspace.document_preview.is_some()
                    || self.elastic_workspace.document_edit.is_some()
                {
                    self.elastic_document_detail_ui(&mut cols[1], ctx, true);
                }
            });
        } else {
            ui.add_enabled_ui(!busy, |ui| panel.search_results(ui, &hits_data, hits));
        }
        self.elastic_workspace.data = hits_data;
        let panel = &mut self.elastic_workspace;
        if let Some(search) = search {
            match search {
                SearchAction::Run(page) => self.run_elastic_search(ctx, page),
                SearchAction::OpenRest => match panel.search_call(panel.search_page) {
                    Ok((method, path, body, _)) => {
                        let body = serde_json::from_str::<Value>(&body)
                            .ok()
                            .and_then(|value| serde_json::to_string_pretty(&value).ok())
                            .unwrap_or(body);
                        match panel.rest.set_query(&format!("{method} {path}\n{body}")) {
                            Ok(()) => self.select_elastic_page(Page::Rest, ctx),
                            Err(error) => panel.status = error,
                        }
                    }
                    Err(error) => panel.status = error,
                },
            }
        }
    }

    /// Finds one document by its ID on the page of documents, and opens it there.
    pub(super) fn open_elastic_document(&mut self, ctx: &Context, index: String, id: &str) {
        self.select_elastic_page(super::Page::Documents, ctx);
        let panel = &mut self.elastic_workspace;
        panel.index = index;
        panel.search_json = true;
        panel.filter = json!({"ids": {"values": [id]}}).to_string();
        panel.field_filter.clear();
        panel.field_value.clear();
        self.run_elastic_search(ctx, 0);
        self.elastic_workspace.wanted_document = Some(id.to_owned());
    }

    pub(super) fn run_elastic_search(&mut self, ctx: &Context, page: usize) {
        let panel = &mut self.elastic_workspace;
        match panel.search_call(page) {
            Ok((method, path, body, mode)) => {
                panel.wanted_document = None;
                panel.close_document();
                panel.requested_search_page = page;
                panel.requested_search_size = panel.search_size;
                self.elastic_workspace_request(ctx, method, path, body, mode);
            }
            Err(error) => panel.status = error,
        }
    }
}

impl Panel {
    fn search_bar(&mut self, ui: &mut Ui, hits: &[Value]) -> Option<SearchAction> {
        let mut search = None;
        ui.horizontal_wrapped(|ui| {
            index_target(ui, &mut self.index, self.dashboard.index_names(), 200.0);
            let kinds = [
                (false, t!("es.search.query_string")),
                (true, t!("es.search.query_dsl")),
            ];
            let kinds = Segmented::new(t!("es.search.kind"), kinds);
            if kinds.show(ui, &mut self.search_json) {
                std::mem::swap(&mut self.filter, &mut self.other_search);
            }
        });
        let submit = if self.search_json {
            ui.add(
                TextField::new(&mut self.filter)
                    .code()
                    .hint(r#"{"match_all": {}}"#)
                    .rows(4),
            );
            false
        } else {
            let response = ui.add(field(
                &mut self.filter,
                &t!("es.search.lucene_hint"),
                f32::INFINITY,
            ));
            response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
        };
        ui.horizontal_wrapped(|ui| {
            ui.add(field(&mut self.field_filter, &t!("es.search.field"), 155.0));
            ui.add(field(&mut self.field_value, &t!("es.search.value"), 155.0));
            if primary(ui, &t!("es.search.search")).clicked() || submit {
                search = Some(SearchAction::Run(0));
            }
            if ui
                .add(ActionButton::secondary(t!("es.search.open_rest")))
                .clicked()
            {
                search = Some(SearchAction::OpenRest);
            }
            let sizes = [5, 10, 25, 50, 100].map(|size| (size, size.to_string()));
            let list = DropDown::new(t!("es.search.size"), sizes)
                .shown(t!("es.search.page_size", count = self.search_size))
                .draw(ui, &self.search_size);
            if let Some(size) = list.picked {
                self.search_size = size;
                search = Some(SearchAction::Run(0));
            }
            let page = self.search_page;
            let same_size = self.search_size == self.last_search_size;
            if ui
                .add(
                    IconButton::new(MenuIcon::ArrowLeft, t!("es.indices.previous"))
                        .normal()
                        .enabled(same_size && page > 0),
                )
                .clicked()
            {
                search = Some(SearchAction::Run(page - 1));
            }
            ui.label(t!("es.search.page", n = page + 1));
            if ui
                .add_enabled(
                    same_size
                        && hits.len() == self.last_search_size
                        && (page + 2) * self.search_size <= 10_000,
                    IconButton::new(MenuIcon::ArrowRight, t!("es.indices.next")).normal(),
                )
                .clicked()
            {
                search = Some(SearchAction::Run(page + 1));
            }
        });
        search
    }

    fn search_results(&mut self, ui: &mut Ui, response: &Value, hits: &[Value]) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                section_title(ui, &t!("es.search.results"));
                if ui
                    .add_enabled(
                        concrete_index(self.index.trim()),
                        ActionButton::secondary(t!("es.document.new")).toolbar(),
                    )
                    .clicked()
                {
                    self.close_document();
                    self.selected_index = self.index.trim().into();
                    self.document.clear();
                    self.document.push_str("{}");
                    self.document_id.clear();
                    self.document_routing.clear();
                    self.document_edit = Some(DocumentEdit::New);
                }
            });
            if response.is_null() {
                ui.label(t!("es.search.run_hint"));
                return;
            }
            let total = &response["hits"]["total"];
            if let Some(count) = total["value"].as_u64().or_else(|| total.as_u64()) {
                let prefix = if total["relation"] == "gte" {
                    "≥ "
                } else {
                    ""
                };
                ui.label(format!(
                    "{prefix}{}",
                    crate::i18n::plural("es.search.hits", count)
                ));
            }
            if hits.is_empty() {
                EmptyState::new(MenuIcon::Search, t!("es.search.no_results"))
                    .inline()
                    .show(ui);
                return;
            }
            self.column_picker(ui, hits);
            ui.horizontal(|ui| {
                if ui
                    .add(ActionButton::secondary(t!("es.search.copy_json")).row())
                    .clicked()
                    && let Ok(json) = serde_json::to_string_pretty(hits)
                {
                    ui.ctx().copy_text(json);
                }
            });
            self.hit_list(ui, hits);
        });
    }

    /// The search for the current page: JSON DSL as written, or a query string, narrowed
    /// by the field filter.
    pub(super) fn search_call(&self, page: usize) -> Result<Call, String> {
        let target = self.index.trim();
        if !valid_search_target(target) {
            return Err(t!("es.error.search_target").into_owned());
        }
        let mut body = serde_json::Map::new();
        let mut query = if self.search_json && !self.filter.trim().is_empty() {
            let input = serde_json::from_str::<serde_json::Map<String, Value>>(&self.filter)
                .map_err(|error| t!("es.error.query_dsl", error = error).into_owned())?;
            if input.contains_key("query") {
                body = input;
                body.remove("query").unwrap_or(Value::Null)
            } else {
                Value::Object(input)
            }
        } else if self.filter.trim().is_empty() {
            json!({"match_all": {}})
        } else {
            json!({"query_string": {"query": self.filter}})
        };
        let field = self.field_filter.trim();
        if !field.is_empty() {
            query = json!({"bool": {
                "must": [query],
                "filter": [{"match": {(field): self.field_value}}],
            }});
        }
        body.insert("query".into(), query);
        body.insert("from".into(), json!(page * self.search_size));
        body.insert("size".into(), json!(self.search_size));
        body.insert("version".into(), json!(true));
        body.insert("seq_no_primary_term".into(), json!(true));
        if !body.contains_key("stored_fields") {
            body.insert("stored_fields".into(), json!(["_routing"]));
            body.entry("_source").or_insert(Value::Bool(true));
        }
        let mode = if body
            .get("_source")
            .is_none_or(|value| value.as_bool() == Some(true))
        {
            "documents"
        } else {
            "documents-filtered"
        };
        Ok((
            reqwest::Method::POST,
            format!("/{target}/_search"),
            Value::Object(body).to_string(),
            mode,
        ))
    }

    /// Includes fields found in any document on the current page.
    fn column_picker(&mut self, ui: &mut Ui, hits: &[Value]) {
        let fields: std::collections::BTreeSet<_> = hits
            .iter()
            .filter_map(|hit| hit["_source"].as_object())
            .flat_map(|source| source.keys())
            .collect();
        SectionHeader::new(t!("es.search.columns")).fold(ui, "es_result_columns", false, |ui| {
            ui.horizontal_wrapped(|ui| {
                for field in fields {
                    let mut checked = self.columns.contains(field);
                    if ui.add(Checkbox::new(&mut checked, field)).changed() {
                        if checked {
                            self.columns.push(field.clone());
                        } else {
                            self.columns.retain(|name| name != field);
                        }
                    }
                }
            });
        });
    }

    fn hit_list(&mut self, ui: &mut Ui, hits: &[Value]) {
        let mut columns = vec![
            TableColumn::new("_id", 100.0, 1.0),
            TableColumn::new("_index", 100.0, 1.0),
        ];
        let fields = self.columns.iter().map(String::as_str);
        columns.extend(fields.map(|name| TableColumn::new(name, 100.0, 1.0)));
        let mut picked = None;
        let (ctx, id) = (ui.ctx().clone(), ui.scope_id().with("elastic-hits"));
        card(ui, |ui| {
            layout::grid(ui, "elastic-hits", &columns, hits.len().min(12), |body| {
                body.rows(layout::ROW_HEIGHT, hits.len(), |mut row| {
                    let hit = &hits[row.index()];
                    let name = hit["_id"].as_str().unwrap_or_default();
                    let index = hit["_index"].as_str().unwrap_or_default();
                    let selected = self.document_id == name && self.selected_index == index;
                    let chosen = table::pick(&ctx, id, selected, &mut row, |row| {
                        let title = table::name(row, name, selected, true);
                        row.col(|ui| layout::long_cell(ui, index));
                        for name in &self.columns {
                            let value = &hit["_source"][name];
                            let text = value.as_str().map_or_else(|| value.to_string(), Into::into);
                            row.col(|ui| layout::long_cell(ui, &text));
                        }
                        title
                    });
                    if chosen {
                        picked = Some(hit);
                    }
                });
            });
        });
        if let Some(hit) = picked {
            self.select_document(hit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_patterns_are_read_only_targets() -> Result<(), String> {
        let panel = Panel {
            index: "logs-*,catalog".into(),
            filter: "{}".into(),
            search_json: true,
            ..Panel::default()
        };
        let (method, path, body, _) = panel.search_call(1)?;
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(path, "/logs-*,catalog/_search");
        assert!(body.contains(r#""from":50"#));
        assert!(body.contains(r#""version":true"#));
        assert!(body.contains(r#""seq_no_primary_term":true"#));
        assert!(!concrete_index("logs-*"));
        for invalid in ["", "a,,b", "../a", "a?x", "a%2fb", "a,-b", "a#b"] {
            assert!(!valid_search_target(invalid), "{invalid}");
        }
        Ok(())
    }
}
