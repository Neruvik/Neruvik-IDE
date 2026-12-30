//! Small building blocks the pages of the workspace share.

use super::{Color32, RichText, Ui, Value, pal};
use crate::badge::Tone;
use crate::button::ActionButton;
use crate::card::Card;
use crate::drop_down::{Choice, Suggestions};
use crate::text_field::TextField;
use crate::theme;
use crate::theme::text;

pub(super) fn field<'a>(text: &'a mut String, hint: &str, width: f32) -> TextField<'a> {
    TextField::new(text).hint(hint).width(width)
}

pub(super) fn index_target<'a>(
    ui: &mut Ui,
    target: &mut String,
    names: impl Iterator<Item = &'a str>,
    width: f32,
) {
    let response = ui.add(field(target, &t!("es.search.target"), width).end(theme::field::END));
    let all = Choice::new("*".to_owned(), t!("es_dashboard.all_indices"));
    let names = names.map(|name| Choice::new(name.to_owned(), name));
    let options: Vec<_> = std::iter::once(all).chain(names).collect();
    let name = t!("es.indices.choose");
    let list = Suggestions::new(&name, &options);
    if let Some(name) = list.show(ui, &response, target) {
        *target = name;
    }
}

pub(super) fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(ActionButton::primary(label))
}

pub(super) fn section_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).strong().size(text::TITLE));
}

pub(super) fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Card::new().dense().show(ui, |ui| content(ui))
}

pub(super) fn health_color(status: &str) -> Color32 {
    match status {
        "green" => pal().green,
        "yellow" => pal().amber,
        "red" => pal().error,
        _ => pal().muted,
    }
}

/// The same for a [`crate::badge::Badge`].
pub(super) fn health_tone(status: &str) -> Tone {
    match status {
        "green" => Tone::Success,
        "yellow" => Tone::Warning,
        "red" => Tone::Error,
        _ => Tone::Neutral,
    }
}

pub(super) fn copyable_text(ui: &mut Ui, id: &str, text: &str) {
    if ui
        .add(ActionButton::secondary(t!("common.copy")).row())
        .clicked()
    {
        ui.ctx().copy_text(text.to_owned());
    }
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, true])
        .max_height(380.0)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).monospace())
                    .selectable(true)
                    .extend(),
            );
        });
}

pub(super) fn show_data(ui: &mut Ui, data: &Value) {
    #[expect(
        clippy::disallowed_methods,
        reason = "a tree of data, not sections of a panel"
    )]
    fn tree(ui: &mut Ui, name: &str, value: &Value) {
        match value {
            Value::Object(map) => {
                egui::CollapsingHeader::new(name)
                    .id_salt(ui.next_auto_id())
                    .default_open(true)
                    .show(ui, |ui| {
                        for (key, value) in map {
                            tree(ui, key, value);
                        }
                    });
            }
            Value::Array(values) => {
                egui::CollapsingHeader::new(format!("{name} · {}", values.len()))
                    .id_salt(ui.next_auto_id())
                    .show(ui, |ui| {
                        for (i, value) in values.iter().enumerate() {
                            tree(ui, &i.to_string(), value);
                        }
                    });
            }
            _ => {
                ui.label(format!("{name}  {value}"));
            }
        }
    }
    egui::ScrollArea::both().show(ui, |ui| {
        if data.is_null() {
            ui.label(t!("es.select_view"));
        } else {
            tree(ui, &t!("es.data"), data);
        }
    });
}
