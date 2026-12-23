//! Renders declarative plugin forms with local widget state.

pub(crate) mod panel;

use egui::{RichText, Ui};
use neruvik_plugin_api::ui::{Control, ControlKind, Event, OutputTab, View};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Form {
    fields: BTreeMap<String, String>,
    edited: BTreeSet<String>,
    output: String,
}

impl Form {
    pub(super) fn set(&mut self, field: &str, value: String) {
        self.fields.insert(field.into(), value);
        self.edited.insert(field.into());
    }

    pub(super) fn update(&mut self, view: &View) {
        for control in controls(view) {
            let initial = match &control.kind {
                ControlKind::Text { initial, .. } | ControlKind::Select { initial, .. } => initial,
                ControlKind::Button { .. }
                | ControlKind::Region { .. }
                | ControlKind::Tabs { .. } => continue,
            };
            let value = self.fields.entry(control.id.clone()).or_default();
            if !self.edited.contains(&control.id)
                || matches!(&control.kind, ControlKind::Select { options, .. } if !options.contains(value))
            {
                value.clone_from(initial);
                self.edited.remove(&control.id);
            }
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, view: &View, enabled: bool) -> Option<Event> {
        let form_id = ui.make_persistent_id(("native-plugin-form", &view.id));
        let action = ui
            .push_id(form_id, |ui| {
                let mut action = None;
                for section in &view.sections {
                    ui.push_id(&section.id, |ui| {
                        if !section.title.is_empty() {
                            ui.label(RichText::new(&section.title).strong());
                        }
                        ui.horizontal_wrapped(|ui| {
                            for control in &section.controls {
                                if self.control(ui, form_id.with(&control.id), control, enabled) {
                                    action = Some(control.id.clone());
                                }
                            }
                        });
                    });
                }
                action
            })
            .inner?;
        Some(Event {
            view: view.id.clone(),
            revision: view.revision,
            action,
            fields: controls(view)
                .filter(|control| {
                    matches!(
                        control.kind,
                        ControlKind::Text { .. } | ControlKind::Select { .. }
                    )
                })
                .filter_map(|control| {
                    let value = self.fields.get(&control.id)?;
                    Some((control.id.clone(), value.clone()))
                })
                .collect(),
        })
    }

    pub(super) fn output<'view>(
        &mut self,
        ui: &mut Ui,
        view: &'view View,
    ) -> Option<&'view OutputTab> {
        if !view.outputs.iter().any(|tab| tab.id == self.output) {
            self.output.clone_from(&view.outputs.first()?.id);
        }
        ui.horizontal_wrapped(|ui| {
            for tab in &view.outputs {
                if ui
                    .selectable_label(tab.id == self.output, &tab.label)
                    .clicked()
                {
                    self.output.clone_from(&tab.id);
                }
            }
        });
        view.outputs.iter().find(|tab| tab.id == self.output)
    }

    fn control(&mut self, ui: &mut Ui, widget: egui::Id, control: &Control, enabled: bool) -> bool {
        let id = &control.id;
        match &control.kind {
            ControlKind::Text { hint, rows, .. } => {
                let value = self.fields.entry(id.clone()).or_default();
                let input = if *rows == 1 {
                    crate::theme::input(value).desired_width(200.0)
                } else {
                    crate::theme::textarea(value)
                        .desired_rows(usize::from(*rows))
                        .desired_width(f32::INFINITY)
                };
                if ui
                    .add(
                        input
                            .id(widget)
                            .hint_text(hint)
                            .font(egui::TextStyle::Monospace),
                    )
                    .changed()
                {
                    self.edited.insert(id.clone());
                }
            }
            ControlKind::Select { options, .. } => {
                let value = self.fields.entry(id.clone()).or_default();
                egui::ComboBox::from_id_salt(id)
                    .selected_text(value.as_str())
                    .show_ui(ui, |ui| {
                        for option in options {
                            if ui.selectable_label(value == option, option).clicked() {
                                value.clone_from(option);
                                self.edited.insert(id.clone());
                            }
                        }
                    });
            }
            ControlKind::Button { label } => {
                return ui.add_enabled(enabled, egui::Button::new(label)).clicked();
            }
            ControlKind::Region { .. } | ControlKind::Tabs { .. } => {}
        }
        false
    }
}

fn controls(view: &View) -> impl Iterator<Item = &Control> {
    view.sections.iter().flat_map(|section| &section.controls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_api::ui::Section;

    fn view(revision: u64, initial: &str) -> View {
        View {
            id: "rest".into(),
            revision,
            sections: vec![Section {
                id: "request".into(),
                title: "Request".into(),
                controls: vec![Control {
                    id: "body".into(),
                    kind: ControlKind::Text {
                        hint: String::new(),
                        rows: 5,
                        initial: initial.into(),
                    },
                }],
            }],
            outputs: Vec::new(),
        }
    }

    #[test]
    fn worker_snapshot_does_not_replace_an_edited_draft() {
        let mut form = Form::default();
        form.update(&view(1, "{}"));
        form.set("body", "{\"draft\":true}".into());
        form.update(&view(1, "{\"new_default\":true}"));
        assert_eq!(form.fields["body"], "{\"draft\":true}");
    }
}
