//! The shard summary: a bar of states and the filtered table.

use super::{Color32, RichText, Ui, Value, field, pal, table, text_cell};

const SHARD_STATES: [&str; 4] = ["STARTED", "INITIALIZING", "RELOCATING", "UNASSIGNED"];

pub(super) fn shard_state_index(row: &Value) -> usize {
    SHARD_STATES
        .iter()
        .position(|state| row["state"].as_str() == Some(state))
        .unwrap_or(SHARD_STATES.len())
}

pub(super) fn shard_state_colors() -> [Color32; 5] {
    [
        pal().green,
        pal().amber,
        pal().blue,
        pal().error,
        pal().muted,
    ]
}

pub(super) fn shards_view(ui: &mut Ui, data: &Value, filter: &mut String) {
    let Some(shards) = data.as_array() else {
        return;
    };
    ui.heading(t!("es.shards.title", count = shards.len()));
    if shards.is_empty() {
        ui.label(t!("es.shards.none"));
        return;
    }

    let colors = shard_state_colors();
    let mut counts = [0; 5];
    for shard in shards {
        counts[shard_state_index(shard)] += 1;
    }
    let (bar, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    let mut x = bar.left();
    for (count, color) in counts.into_iter().zip(colors) {
        let end = x + bar.width() * (count as f32 / shards.len() as f32);
        if count > 0 {
            ui.painter().rect_filled(
                egui::Rect::from_min_max(egui::pos2(x, bar.top()), egui::pos2(end, bar.bottom())),
                0.0,
                color,
            );
        }
        x = end;
    }
    ui.horizontal_wrapped(|ui| {
        for (i, label) in [
            t!("es.shards.active"),
            t!("es.shards.initializing"),
            t!("es.shards.relocating"),
            t!("es.shards.unassigned"),
            t!("es.shards.other"),
        ]
        .into_iter()
        .enumerate()
        {
            if i < SHARD_STATES.len() || counts[i] > 0 {
                ui.label(
                    RichText::new(format!("{label}  {}", counts[i]))
                        .color(colors[i])
                        .strong(),
                );
            }
        }
    });
    ui.add(field(filter, &t!("es.shards.filter"), 280.0));
    let query = filter.trim().to_lowercase();
    let mut matching = shards
        .iter()
        .filter(|row| {
            query.is_empty()
                || ["index", "node", "state"].into_iter().any(|key| {
                    row[key]
                        .as_str()
                        .is_some_and(|text| text.to_lowercase().contains(&query))
                })
        })
        .peekable();
    if matching.peek().is_none() {
        ui.label(t!("es.shards.no_match"));
        return;
    }
    table(
        ui,
        "elastic-shards",
        &[
            t!("es.shards.col_index"),
            t!("es.shards.col_shard"),
            t!("es.shards.col_type"),
            t!("es.shards.col_state"),
            t!("es.shards.col_node"),
            t!("es.shards.col_documents"),
            t!("es.shards.col_size"),
            t!("es.shards.col_reason"),
        ],
        |ui| {
            for row in matching {
                let name = row["index"].as_str().unwrap_or("—");
                ui.add_sized([180.0, 20.0], egui::Label::new(name).truncate())
                    .on_hover_text(name);
                text_cell(ui, row, "shard");
                ui.label(match row["prirep"].as_str() {
                    Some("p") => t!("es.shards.primary"),
                    Some("r") => t!("es.shards.replica"),
                    _ => "—".into(),
                });
                ui.label(
                    RichText::new(row["state"].as_str().unwrap_or("—"))
                        .color(colors[shard_state_index(row)]),
                );
                for key in ["node", "docs", "store", "unassigned.reason"] {
                    text_cell(ui, row, key);
                }
                ui.end_row();
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use crate::elastic_workspace::{Context, json};

    #[test]
    fn shard_summary_counts_states_and_filter_limits_rows() {
        let ctx = Context::default();
        let data = json!([
            {"index": "catalogue", "state": "STARTED", "prirep": "p", "node": "blue"},
            {"index": "orders", "state": "UNASSIGNED", "prirep": "r", "unassigned.reason": "NODE_LEFT"},
            {"index": "archive", "state": "UNKNOWN"},
        ]);
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                shards_view(ui, &data, &mut "orders".into());
            });
        });
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        for expected in [
            "Active  1",
            "Unassigned  1",
            "Other  1",
            "orders",
            "NODE_LEFT",
        ] {
            assert!(text.contains(&expected), "{text:?}");
        }
        assert!(!text.contains(&"catalogue"));
        assert!(!text.contains(&"archive"));
    }
}
