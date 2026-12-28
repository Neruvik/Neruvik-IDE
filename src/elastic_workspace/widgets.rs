//! Small building blocks the pages of the workspace share.

use super::{Color32, Frame, RichText, Stroke, Ui, Value, pal};
use crate::button::ActionButton;

pub(super) fn field<'a>(text: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    crate::theme::input(text)
        .font(egui::FontId::proportional(12.0))
        .margin(egui::Margin::symmetric(7, 4))
        .min_size(egui::vec2(0.0, 25.0))
        .hint_text(hint)
        .desired_width(width)
}

pub(super) fn index_target<'a>(
    ui: &mut Ui,
    id: &str,
    target: &mut String,
    names: impl Iterator<Item = &'a str>,
    width: f32,
) {
    ui.add(field(target, &t!("es.search.target"), width));
    egui::ComboBox::from_id_salt(id)
        .width(28.0)
        .selected_text("")
        .show_ui(ui, |ui| {
            ui.selectable_value(target, "*".into(), t!("es_dashboard.all_indices"));
            for name in names {
                if ui.selectable_label(target == name, name).clicked() {
                    name.clone_into(target);
                }
            }
        });
}

pub(super) fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(ActionButton::primary(label))
}

pub(super) fn section_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).strong().size(19.0));
}

pub(super) fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(6)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        })
        .inner
}

pub(super) fn health_color(status: &str) -> Color32 {
    match status {
        "green" => pal().green,
        "yellow" => pal().amber,
        "red" => pal().error,
        _ => pal().muted,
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
