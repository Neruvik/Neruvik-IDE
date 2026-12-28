//! Selecting, creating, saving and deleting one document.

use super::{
    Call, Context, Panel, SearchSource, Ui, Value, card, document, field, primary, section_title,
};
use crate::button::ActionButton;
use crate::dialog::{Answer, Confirm};
use neruvik_plugin_api::elastic::{concrete_index, encode_segment};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DocumentEdit {
    New,
    Update,
}

impl Panel {
    pub(super) fn close_document(&mut self) {
        self.document_preview = None;
        self.document_edit = None;
        self.pending = None;
        self.seq = None;
    }

    pub(super) fn select_document(&mut self, hit: &Value) {
        let Some(preview) = document::Preview::from_hit(hit) else {
            return;
        };
        self.pending = None;
        self.document_id = preview.id.clone();
        self.document_routing = document::routing(hit).unwrap_or_default().into();
        self.selected_index = preview.index.clone();
        self.document = preview.source().unwrap_or("null").into();
        self.seq = preview.edit_version();
        self.selected_source_complete =
            self.search_source == SearchSource::Full && hit["_source"].is_object();
        self.document_preview = Some(preview);
        self.document_edit = None;
    }

    pub(super) fn can_save_selected(&self) -> bool {
        self.seq.is_some() && self.selected_source_complete
    }

    pub(super) fn document_editor(&mut self, ui: &mut Ui, edit: DocumentEdit) -> Option<Call> {
        let title = match edit {
            DocumentEdit::New => t!("es.document.new"),
            DocumentEdit::Update => t!("es.document.edit"),
        };
        card(ui, |ui| {
            section_title(ui, &title);
            ui.label(t!("es.document.index", index = self.selected_index));
            if edit == DocumentEdit::New {
                ui.add(field(&mut self.document_id, &t!("es.document.id"), 240.0));
                ui.add(field(
                    &mut self.document_routing,
                    &t!("es.analysis.routing"),
                    180.0,
                ));
            } else {
                ui.label(&self.document_id);
            }
            ui.add(
                crate::theme::textarea(&mut self.document)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(12)
                    .desired_width(f32::INFINITY),
            );
            let (save, cancel) = ui
                .horizontal(|ui| {
                    (
                        primary(ui, &t!("common.save")).clicked(),
                        ui.add(ActionButton::secondary(t!("common.cancel")))
                            .clicked(),
                    )
                })
                .inner;
            if cancel {
                self.document_edit = None;
            }
            if !save {
                return None;
            }
            if let Err(error) =
                serde_json::from_str::<serde_json::Map<String, Value>>(&self.document)
            {
                self.status = t!("es.document.invalid", error = error).into_owned();
                return None;
            }
            match edit {
                DocumentEdit::New => self.create_document(),
                DocumentEdit::Update => self.versioned_path().map(|path| {
                    (
                        reqwest::Method::PUT,
                        format!("{path}&refresh=wait_for"),
                        self.document.clone(),
                        "document-update",
                    )
                }),
            }
        })
    }

    fn create_document(&self) -> Option<Call> {
        if !concrete_index(&self.selected_index) {
            return None;
        }
        let index = encode_segment(&self.selected_index);
        let id = self.document_id.trim();
        let (method, path) = if id.is_empty() {
            (
                reqwest::Method::POST,
                format!("/{index}/_doc?refresh=wait_for"),
            )
        } else {
            (
                reqwest::Method::PUT,
                format!("/{index}/_create/{}?refresh=wait_for", encode_segment(id)),
            )
        };
        Some((
            method,
            self.with_routing(path),
            self.document.clone(),
            "document-create",
        ))
    }

    /// Asks before the selected document is deleted.
    pub(super) fn document_confirmation(&mut self, ctx: &Context) -> Option<Call> {
        if self.pending.as_deref() != Some("document") {
            return None;
        }
        let title = t!(
            "es.document.confirm_question",
            id = self.document_id,
            index = self.selected_index
        );
        let answer = Confirm::new("elastic-document-confirm", title, t!("es.document.confirm"))
            .danger()
            .enabled(self.job.is_none())
            .show(ctx, |ui| {
                ui.label(t!("es.document.delete_details"));
            })?;
        self.pending = None;
        if answer != Answer::Confirm {
            return None;
        }
        let path = self.versioned_path()?;
        Some((
            reqwest::Method::DELETE,
            format!("{path}&refresh=wait_for"),
            String::new(),
            "document-delete",
        ))
    }

    /// The selected document's path, conditional on the version it was read at.
    pub(super) fn versioned_path(&self) -> Option<String> {
        let (seq, term) = self.seq?;
        if !concrete_index(&self.selected_index) || self.document_id.is_empty() {
            return None;
        }
        Some(self.with_routing(format!(
            "/{}/_doc/{}?if_seq_no={seq}&if_primary_term={term}",
            encode_segment(&self.selected_index),
            encode_segment(&self.document_id)
        )))
    }

    fn with_routing(&self, mut path: String) -> String {
        if !self.document_routing.is_empty() {
            path.push_str("&routing=");
            path.push_str(&encode_segment(&self.document_routing));
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elastic_workspace::{elasticsearch, json};

    #[test]
    fn saving_requires_a_complete_source_but_deletion_only_requires_a_version() {
        let mut panel = Panel {
            index: "catalog".into(),
            search_json: true,
            filter: r#"{"query":{"match_all":{}},"_source":["title"]}"#.into(),
            ..Panel::default()
        };
        assert_eq!(
            panel.search_call(0).expect("valid search").3,
            "documents-filtered"
        );
        let mut hit = json!({
            "_index": "catalog",
            "_id": "article",
            "_seq_no": 1,
            "_primary_term": 1,
        });
        panel.select_document(&hit);
        assert!(!panel.can_save_selected());
        assert!(panel.versioned_path().is_some());

        hit["_source"] = json!({"title": "Article"});
        panel.search_source = SearchSource::Filtered;
        panel.select_document(&hit);
        assert!(!panel.can_save_selected());
        assert!(panel.versioned_path().is_some());

        panel.search_source = SearchSource::Full;
        panel.select_document(&hit);
        assert!(panel.can_save_selected());
    }

    #[test]
    fn document_ids_are_single_path_segments() {
        let id = encode_segment("a/b ?#");
        let url = elasticsearch::endpoint("http://localhost:9200", &format!("/products/_doc/{id}"))
            .unwrap();
        assert_eq!(url.path(), "/products/_doc/a%2Fb%20%3F%23");
    }
}
