//! Renders declarative plugin forms with local widget state.

pub(crate) mod fields;
pub(crate) mod panel;

use crate::button::ActionButton;
use crate::tabs::TabStrip;
use egui::{RichText, Ui};
use fields::{Edit, Labels, Rows, TYPING};
use neruvik_plugin_api::ui::{Control, ControlKind, Event, OutputTab, Pick, Section, View};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Form {
    fields: BTreeMap<String, String>,
    edited: BTreeSet<String>,
    output: String,
    labels: Labels,
    /// The project, for paths. Without one they are not made relative.
    root: PathBuf,
    /// A field that asks for the form again was typed in at this time.
    typing: Option<(String, f64)>,
    /// Changed fields that the plugin has not heard of.
    changed: VecDeque<String>,
    /// The values that the plugin got with the last event, and its field when it was a change.
    asked: BTreeMap<String, String>,
    asked_by: Option<String>,
}

impl Form {
    pub(super) fn set(&mut self, field: &str, value: String) {
        self.fields.insert(field.into(), value);
        self.edited.insert(field.into());
    }

    /// Takes a snapshot that does not answer anything, such as the first one of a worker. It is
    /// about the values that the plugin starts with, so it hears of those that are different.
    pub(super) fn mount(&mut self, view: &View) {
        self.update(view);
        self.changed.clear();
        for control in view.controls() {
            let id = &control.id;
            let refresh = control.field().is_some_and(|field| field.refresh);
            if refresh
                && self.edited.contains(id)
                && self.fields.get(id) != control.initial().as_ref()
            {
                self.changed.push_back(id.clone());
            }
        }
    }

    /// Takes the answer to an event, with the values that it sets. What the person entered since
    /// the event stays.
    pub(super) fn answer(&mut self, view: &View) {
        self.update(view);
        let same = |form: &Self, field: &str| form.fields.get(field) == form.asked.get(field);
        if self
            .asked_by
            .as_ref()
            .is_some_and(|field| !same(self, field))
        {
            return;
        }
        for (field, value) in &view.set {
            // A field that is new in this view was not among the values.
            if same(self, field) || !self.asked.contains_key(field) {
                self.set(field, value.clone());
            }
        }
    }

    fn update(&mut self, view: &View) {
        self.labels.learn(view);
        for control in view.controls() {
            let Some(initial) = control.initial() else {
                continue;
            };
            let value = self.fields.entry(control.id.clone()).or_default();
            if !self.edited.contains(&control.id)
                || matches!(&control.kind, ControlKind::Select { options, .. } if !options.contains(value))
            {
                *value = initial;
                self.edited.remove(&control.id);
            }
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, view: &View, enabled: bool) -> Option<Event> {
        let form_id = ui.make_persistent_id(("native-plugin-form", &view.id));
        let mut edits = Vec::new();
        let mut action = ui
            .push_id(form_id, |ui| {
                let mut action = None;
                // Rows of a settings form that follow each other share a card.
                for sections in view.sections.chunk_by(|a, b| a.is_row() && b.is_row()) {
                    if sections[0].is_row() {
                        edits.extend(self.rows(ui, form_id, sections, enabled));
                        continue;
                    }
                    for section in sections {
                        ui.push_id(&section.id, |ui| {
                            if !section.title.is_empty() {
                                ui.label(RichText::new(&section.title).strong());
                            }
                            ui.horizontal_wrapped(|ui| {
                                for control in &section.controls {
                                    if self.control(ui, form_id.with(&control.id), control, enabled)
                                    {
                                        action = Some(control.id.clone());
                                    }
                                }
                            });
                        });
                    }
                }
                action
            })
            .inner;
        let now = ui.input(|input| input.time);
        for edit in edits {
            action = self.edited(view, edit, now).or(action);
        }
        let changed = action.is_none();
        let action = action.or_else(|| self.next_change(view, ui.ctx(), enabled))?;
        let fields: BTreeMap<_, _> = view
            .controls()
            .filter(|control| control.initial().is_some())
            .filter_map(|control| {
                let value = self.fields.get(&control.id)?;
                Some((control.id.clone(), value.clone()))
            })
            .collect();
        self.asked.clone_from(&fields);
        self.asked_by = changed.then(|| action.clone());
        Some(Event {
            view: view.id.clone(),
            revision: view.revision,
            action,
            fields,
        })
    }

    fn rows(&self, ui: &mut Ui, id: egui::Id, sections: &[Section], enabled: bool) -> Vec<Edit> {
        let rows = Rows {
            id,
            values: &self.fields,
            labels: &self.labels,
            secrets: BTreeMap::new(),
            targets: &[],
            loading: false,
            enabled,
        };
        let card = crate::runs::card::frame(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut edits = Vec::new();
            for section in sections {
                edits.extend(rows.show(ui, section, |_| false));
            }
            edits
        });
        card.inner
    }

    /// Takes over what the person did with a field. Returns the button that was clicked.
    fn edited(&mut self, view: &View, edit: Edit, now: f64) -> Option<String> {
        let (field, typing) = match edit {
            Edit::Value {
                field,
                value,
                typing,
            } => {
                self.set(&field, value);
                (field, typing)
            }
            Edit::Pick(field, pick) => {
                self.pick(&field, pick)?;
                (field, false)
            }
            Edit::Left(field) => {
                self.typing.take_if(|(typed, _)| *typed == field)?;
                self.change(field);
                return None;
            }
            Edit::Click(button) => return Some(button),
            // A view with a secret does not get into a panel.
            Edit::Secret(..) => return None,
        };
        if view.accepts_action(&field) {
            if typing {
                if let Some((before, _)) = self.typing.replace((field.clone(), now))
                    && before != field
                {
                    self.change(before);
                }
            } else {
                self.typing.take_if(|(typed, _)| *typed == field);
                self.change(field);
            }
        }
        None
    }

    fn pick(&mut self, field: &str, pick: Pick) -> Option<()> {
        let current = self.fields.get(field).map_or("", String::as_str);
        let picked = fields::pick(&self.root, current, pick)?;
        self.set(field, picked);
        Some(())
    }

    fn change(&mut self, field: String) {
        if !self.changed.contains(&field) {
            self.changed.push_back(field);
        }
    }

    /// The change that the plugin should hear of now: one at a time, and once the person stopped
    /// typing for a moment.
    fn next_change(&mut self, view: &View, ctx: &egui::Context, enabled: bool) -> Option<String> {
        if let Some((field, since)) = &self.typing {
            let left = since + TYPING - ctx.input(|input| input.time);
            if left > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            } else {
                let field = field.clone();
                self.typing = None;
                self.change(field);
            }
        }
        if !enabled {
            return None;
        }
        // The answer before can have taken the field away.
        self.changed.retain(|field| view.accepts_action(field));
        self.changed.pop_front()
    }

    /// The tabs of what a plugin gives out: the selected one, and the ID it has for
    /// [`crate::tabs::panel`].
    pub(super) fn output<'view>(
        &mut self,
        ui: &mut Ui,
        name: &str,
        view: &'view View,
    ) -> Option<(&'view OutputTab, egui::Id)> {
        if !view.outputs.iter().any(|tab| tab.id == self.output) {
            self.output.clone_from(&view.outputs.first()?.id);
        }
        let tabs = view.outputs.iter().map(|tab| (tab.id.clone(), &tab.label));
        let shown = TabStrip::new(name, tabs).show(ui, &mut self.output);
        let tab = view.outputs.iter().find(|tab| tab.id == self.output)?;
        Some((tab, shown.selected))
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
                return ui
                    .add_enabled(enabled, ActionButton::secondary(label))
                    .clicked();
            }
            ControlKind::Region { .. } | ControlKind::Tabs { .. } | ControlKind::Field(_) => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            set: BTreeMap::new(),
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

    fn settings(mode: &str, set: Option<&str>) -> View {
        let controls = serde_json::json!([
            {"id": "mode", "kind": "field", "label": "Mode", "refresh": true,
             "input": {"type": "text", "initial": mode}},
            {"id": "place", "kind": "field", "label": "Place", "input": {"type": "text"}},
        ]);
        let section = serde_json::json!({"id": "row", "title": "Row", "controls": controls});
        let mut view: View = serde_json::from_value(
            serde_json::json!({"id": "form", "revision": 1, "sections": [section]}),
        )
        .unwrap();
        view.set
            .extend(set.map(|value| ("place".into(), value.into())));
        assert!(view.is_valid());
        view
    }

    /// Draws a frame and gives the event that is sent in it.
    fn frame(form: &mut Form, view: &View, enabled: bool) -> Option<Event> {
        use crate::RunUiQuiet as _;
        let ctx = egui::Context::default();
        let mut event = None;
        let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            event = form.show(ui, view, enabled).or(event.take());
        });
        event
    }

    fn change(form: &mut Form, view: &View, field: &str, value: &str) {
        let edit = Edit::Value {
            field: field.into(),
            value: value.into(),
            typing: false,
        };
        assert_eq!(form.edited(view, edit, 0.0), None);
    }

    #[test]
    fn a_changed_field_is_an_event_and_its_answer_sets_another() {
        let mut form = Form::default();
        form.mount(&settings("", None));
        let view = settings("", None);
        change(&mut form, &view, "place", "typed");
        assert!(frame(&mut form, &view, true).is_none(), "it does not ask");
        change(&mut form, &view, "mode", "new");
        assert!(
            frame(&mut form, &view, false).is_none(),
            "the worker is busy"
        );
        let event = frame(&mut form, &view, true).unwrap();
        assert_eq!((&*event.action, &*event.fields["place"]), ("mode", "typed"));
        form.answer(&settings("", Some("/new")));
        assert_eq!(form.fields["place"], "/new");
        assert!(frame(&mut form, &view, true).is_none(), "once");
    }

    #[test]
    fn an_answer_about_older_values_sets_nothing_that_is_newer() {
        let view = settings("", None);
        let sent = |form: &mut Form| {
            form.mount(&view);
            change(form, &view, "mode", "a");
            frame(form, &view, true).unwrap();
        };
        let (mut form, mut other) = (Form::default(), Form::default());
        sent(&mut form);
        change(&mut form, &view, "place", "typed");
        form.answer(&settings("", Some("/a")));
        assert_eq!(form.fields["place"], "typed");
        // The value that it depends on is gone; the next answer is about the new one.
        sent(&mut other);
        change(&mut other, &view, "mode", "b");
        other.answer(&settings("", Some("/a")));
        assert_eq!(other.fields["place"], "");
        assert_eq!(frame(&mut other, &view, true).unwrap().action, "mode");
        other.answer(&settings("", Some("/b")));
        assert_eq!(other.fields["place"], "/b");
    }

    #[test]
    fn a_worker_that_started_again_hears_of_the_draft() {
        let mut form = Form::default();
        let view = settings("", None);
        form.mount(&view);
        change(&mut form, &view, "mode", "a");
        frame(&mut form, &view, true).unwrap();
        form.mount(&view);
        assert_eq!(frame(&mut form, &view, true).unwrap().fields["mode"], "a");
        form.mount(&settings("a", None));
        assert!(frame(&mut form, &view, true).is_none(), "it knows");
    }
}
