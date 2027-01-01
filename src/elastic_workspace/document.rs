use super::{App, Context, DocumentEdit, RichText, Stroke, Ui, Value, card, pal};
use crate::button::ActionButton;
use crate::tabs::{self, TabStrip};
use crate::theme::text;
use crate::ui::editor::{Highlight, Source, syntax_for};
use egui::{Align, FontId, Frame, Label, Layout, Margin, ScrollArea, WidgetText};
use std::path::Path;

pub(super) fn routing(hit: &Value) -> Option<&str> {
    hit["_routing"]
        .as_str()
        .or_else(|| hit["fields"]["_routing"][0].as_str())
}

pub(super) struct Preview {
    pub(super) index: String,
    pub(super) id: String,
    title: Option<String>,
    source: Option<SourceJson>,
    version: Option<i64>,
    sequence: Option<i64>,
    primary_term: Option<i64>,
    metadata: bool,
}

impl Preview {
    pub(super) fn from_hit(hit: &Value) -> Option<Self> {
        let source = hit.get("_source");
        Some(Self {
            index: hit["_index"].as_str()?.into(),
            id: hit["_id"].as_str()?.into(),
            title: source
                .and_then(|value| value["title"].as_str())
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_owned),
            source: source
                .and_then(|value| serde_json::to_string_pretty(value).ok())
                .map(SourceJson::new),
            version: hit["_version"].as_i64(),
            sequence: hit["_seq_no"].as_i64(),
            primary_term: hit["_primary_term"].as_i64(),
            metadata: false,
        })
    }

    pub(super) fn source(&self) -> Option<&str> {
        self.source.as_ref().map(|source| source.text.as_str())
    }

    pub(super) fn edit_version(&self) -> Option<(i64, i64)> {
        self.sequence
            .zip(self.primary_term)
            .filter(|(sequence, term)| *sequence >= 0 && *term > 0)
    }

    fn show(&mut self, ui: &mut Ui, highlighting: &Source<'_>, compact: bool) {
        let title = self
            .title
            .as_deref()
            .map_or_else(|| t!("es.preview.document", id = self.id), Into::into);
        ui.label(RichText::new(&*title).strong().size(text::TITLE));
        ui.label(
            RichText::new(format!("{} / {}", self.index, self.id))
                .monospace()
                .color(pal().muted),
        );
        ui.add_space(12.0);
        let width = ui.available_width();
        if compact {
            let tabs = [(false, "_source".into()), (true, t!("es.preview.metadata"))];
            let tab = TabStrip::new(title, tabs).show(ui, &mut self.metadata);
            tabs::panel(ui, tab.selected, |ui| {
                if self.metadata {
                    self.metadata_card(ui);
                } else {
                    self.source_card(ui, highlighting);
                }
            });
        } else if width >= 740.0 {
            ui.horizontal_top(|ui| {
                let source_width = (width - ui.spacing().item_spacing.x) * 0.67;
                ui.allocate_ui_with_layout(
                    egui::vec2(source_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| self.source_card(ui, highlighting),
                );
                ui.vertical(|ui| self.metadata_card(ui));
            });
        } else {
            self.source_card(ui, highlighting);
            self.metadata_card(ui);
        }
    }

    fn source_card(&mut self, ui: &mut Ui, highlighting: &Source<'_>) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t!("es.preview.source")).strong());
                ui.label(RichText::new("_source").monospace().color(pal().muted));
                if let Some(source) = &self.source {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(ActionButton::secondary(t!("es.preview.copy_json")).row())
                            .clicked()
                        {
                            ui.ctx().copy_text(source.text.clone());
                        }
                    });
                }
            });
            ui.add_space(6.0);
            if let Some(source) = &mut self.source {
                source.show(ui, highlighting);
            } else {
                ui.label(RichText::new(t!("es.preview.source_unavailable")).color(pal().muted));
            }
        });
    }

    fn metadata_card(&self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(RichText::new(t!("es.preview.metadata")).strong());
            ui.separator();
            let version = self.version.map(|value| value.to_string());
            let sequence = self.sequence.map(|value| value.to_string());
            let primary_term = self.primary_term.map(|value| value.to_string());
            let fields = [
                ("_index", Some(self.index.as_str())),
                ("_id", Some(self.id.as_str())),
                ("_version", version.as_deref()),
                ("_seq_no", sequence.as_deref()),
                ("_primary_term", primary_term.as_deref()),
            ];
            egui::Grid::new("elastic-document-metadata")
                .num_columns(2)
                .max_col_width((ui.available_width() - 130.0).max(85.0))
                .spacing([16.0, 10.0])
                .striped(true)
                .show(ui, |ui| {
                    for (key, value) in fields {
                        ui.label(RichText::new(key).monospace().color(pal().muted));
                        ui.add(
                            Label::new(RichText::new(value.unwrap_or("—")).monospace())
                                .wrap()
                                .selectable(true),
                        );
                        ui.end_row();
                    }
                });
        });
    }
}

pub(super) struct SourceJson {
    pub(super) text: String,
    line_numbers: String,
    highlight: Highlight,
}

impl SourceJson {
    pub(super) fn new(text: String) -> Self {
        let lines = text.lines().count();
        let width = lines.to_string().len();
        let line_numbers = (1..=lines)
            .map(|line| format!("{line:>width$}"))
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            text,
            line_numbers,
            highlight: Highlight::default(),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, highlighting: &Source<'_>) {
        Frame::new()
            .fill(pal().base)
            .stroke(Stroke::new(1.0_f32, pal().line))
            .inner_margin(Margin::same(8))
            .corner_radius(4)
            .show(ui, |ui| {
                ScrollArea::both()
                    .id_salt("elastic-json-source")
                    .auto_shrink([false, true])
                    .max_height(340.0)
                    .show(ui, |ui| {
                        self.lines(ui, highlighting, true);
                    });
            });
    }

    /// The same in all the room there is, without a frame.
    pub(super) fn fill(&mut self, ui: &mut Ui, highlighting: &Source<'_>, numbers: bool) {
        ScrollArea::both()
            .id_salt("elastic-json-fill")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inside = Frame::new().inner_margin(Margin::symmetric(12, 8));
                inside.show(ui, |ui| self.lines(ui, highlighting, numbers));
            });
    }

    fn lines(&mut self, ui: &mut Ui, highlighting: &Source<'_>, numbers: bool) {
        ui.horizontal_top(|ui| {
            if numbers {
                let numbers = RichText::new(&self.line_numbers)
                    .font(highlighting.font.clone())
                    .color(pal().muted);
                ui.add(Label::new(numbers).selectable(false).extend());
                ui.separator();
            }
            let galley = self.highlight.galley(ui, &self.text, highlighting);
            ui.add(Label::new(WidgetText::Galley(galley)).selectable(true));
        });
    }
}

impl App {
    pub(super) fn elastic_document_detail_ui(&mut self, ui: &mut Ui, ctx: &Context, compact: bool) {
        let panel = &mut self.elastic_workspace;
        let busy = panel.job.is_some();
        if ui
            .add_enabled(
                !busy,
                ActionButton::secondary(t!("es.preview.back")).toolbar(),
            )
            .clicked()
        {
            panel.close_document();
            return;
        }
        if let Some(edit) = panel.document_edit {
            let call = ui
                .add_enabled_ui(!busy, |ui| panel.document_editor(ui, edit))
                .inner;
            if let Some((method, path, body, mode)) = call {
                self.elastic_workspace_request(ctx, method, path, body, mode);
            }
        } else {
            self.elastic_document_preview_ui(ui, compact);
        }
    }

    fn elastic_document_preview_ui(&mut self, ui: &mut Ui, compact: bool) {
        let Some(preview) = &mut self.elastic_workspace.document_preview else {
            return;
        };
        ui.add_space(8.0);
        let font = FontId::monospace(text::CODE);
        let highlighting = Source {
            syntax: syntax_for(&self.syntax, Path::new("document.json")),
            syntax_set: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: ui.fonts_mut(|fonts| fonts.row_height(&font)),
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let id = ui.scope_id().with((&preview.index, &preview.id));
        ui.push_id(id, |ui| preview.show(ui, &highlighting, compact));
        let panel = &mut self.elastic_workspace;
        let call = ui
            .add_enabled_ui(panel.job.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let mut edit = ui.add_enabled(
                        panel.can_save_selected(),
                        ActionButton::secondary(t!("es.document.edit")).toolbar(),
                    );
                    if !panel.can_save_selected() {
                        edit = edit.on_disabled_hover_text(t!("es.document.incomplete_source"));
                    }
                    if edit.clicked() {
                        if let Some(source) =
                            panel.document_preview.as_ref().and_then(Preview::source)
                        {
                            panel.document = source.into();
                        }
                        panel.document_edit = Some(DocumentEdit::Update);
                        panel.pending = None;
                    }
                    if ui
                        .add_enabled(
                            panel.seq.is_some(),
                            ActionButton::danger_outlined(t!("es.document.delete_selected"))
                                .toolbar(),
                        )
                        .clicked()
                    {
                        panel.pending = Some("document".into());
                    }
                });
                panel.document_confirmation(ui.ctx())
            })
            .inner;
        if let Some((method, path, body, mode)) = call {
            let ctx = ui.ctx().clone();
            self.elastic_workspace_request(&ctx, method, path, body, mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_hit_without_source_or_version_still_has_a_preview() {
        let preview = Preview::from_hit(&json!({
            "_index": "logs-2026",
            "_id": "doc/one",
            "_seq_no": 7,
        }))
        .expect("search hit with an index and document ID");

        assert_eq!(preview.index, "logs-2026");
        assert_eq!(preview.id, "doc/one");
        assert!(preview.title.is_none());
        assert!(preview.source().is_none());
        assert!(preview.version.is_none());
        assert_eq!(preview.sequence, Some(7));
        assert!(preview.edit_version().is_none());
    }
}
