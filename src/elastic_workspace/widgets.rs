//! Small building blocks the pages of the workspace share.

use super::{Color32, RichText, Ui, Value, pal};
use crate::badge::Tone;
use crate::button::ActionButton;
use crate::card::Card;
use crate::drop_down::{Choice, Suggestions};
use crate::text_field::TextField;
use crate::theme;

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
    ui.label(RichText::new(title).strong().size(19.0));
}

pub(super) fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Card::new().dense().show(ui, |ui| {
        // Every other row of a table stands out from the card.
        ui.visuals_mut().faint_bg_color = pal().panel;
        content(ui)
    })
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

pub(super) fn table(
    ui: &mut Ui,
    id: &str,
    headers: &[impl AsRef<str>],
    rows: impl FnOnce(&mut Ui),
) {
    card(ui, |ui| {
        let minimum = (ui.available_width() / headers.len() as f32 - 16.0).clamp(35.0, 170.0);
        egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
            egui::Grid::new(id)
                .striped(true)
                .num_columns(headers.len())
                .min_col_width(minimum)
                .spacing([16.0, 7.0])
                .show(ui, |ui| {
                    for header in headers {
                        ui.label(RichText::new(header.as_ref()).strong().color(pal().muted));
                    }
                    ui.end_row();
                    rows(ui);
                });
        });
    });
}

pub(super) fn text_cell(ui: &mut Ui, row: &Value, key: &str) {
    ui.label(
        row[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .unwrap_or("—"),
    );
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

pub(super) fn table_value(ui: &mut Ui, value: &str) {
    ui.add_sized([128.0, 20.0], egui::Label::new(value).truncate())
        .on_hover_text(value);
}
