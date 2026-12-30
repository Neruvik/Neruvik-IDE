use crate::list_row::ListRow;
use crate::pal;
use crate::table::{self, Order};
use crate::theme;
use crate::theme::text;
use egui::{Align, Color32, FontId, Layout, RichText, ScrollArea, TextStyle, Ui};
use egui_extras::{Column, TableBody, TableBuilder};
use std::borrow::Cow;

pub(super) fn compact(ui: &mut Ui) {
    let style = ui.style_mut();
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.interact_size.y = 25.0;
    style.spacing.button_padding = egui::vec2(7.0, 3.0);
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(text::SMALL));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(text::SMALL));
    style.visuals.faint_bg_color = pal().card;
}

pub(super) fn column<R>(ui: &mut Ui, width: f32, draw: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(width.max(0.0), 0.0),
        Layout::top_down(Align::Min),
        |ui| {
            ui.set_width(width.max(0.0));
            draw(ui)
        },
    )
    .inner
}

pub(super) struct TableColumn<'a> {
    label: Cow<'a, str>,
    minimum: f32,
    weight: f32,
    numbers: bool,
    title: Title,
}

enum Title {
    Plain,
    /// The rows can be ordered by the column, and have this order by it now.
    Sortable(Option<Order>),
}

impl<'a> TableColumn<'a> {
    pub(super) fn new(label: impl Into<Cow<'a, str>>, minimum: f32, weight: f32) -> Self {
        Self {
            label: label.into(),
            minimum,
            weight,
            numbers: false,
            title: Title::Plain,
        }
    }

    /// Has numbers, which are at the right: draw them with [`number`].
    pub(super) fn numbers(mut self) -> Self {
        self.numbers = true;
        self
    }

    /// The rows can be ordered by it, and `order` is the one they have by it now.
    pub(super) fn sorted(mut self, order: Option<Order>) -> Self {
        self.title = Title::Sortable(order);
        self
    }
}

pub(super) const ROW_HEIGHT: f32 = theme::table::ROW;

/// The least width of a table with these columns.
fn least_width(ui: &Ui, columns: &[TableColumn<'_>]) -> f32 {
    // Around each cell and between two columns, as the table lays them out.
    let style = &ui.visuals().table;
    let spacing = columns.len() as f32 * style.cell_margin.sum().x
        + columns.len().saturating_sub(1) as f32 * style.column_stroke.width;
    let minimum = columns.iter().map(|column| column.minimum).sum::<f32>();
    // With the vertical scroll bar, so that the last column stays visible beside it.
    minimum + spacing + ui.spacing().scroll.allocated_width() + 2.0
}

/// How many of these columns there is room for, not fewer than `kept`. The others have to be in
/// the details of the row.
pub(super) fn fitting(ui: &Ui, columns: &[TableColumn<'_>], kept: usize) -> usize {
    let room = ui.available_width();
    (kept..=columns.len())
        .rev()
        .find(|count| least_width(ui, &columns[..*count]) <= room)
        .unwrap_or(kept)
}

/// Draws a table. Gives back the column whose title was pressed.
#[expect(
    clippy::disallowed_methods,
    reason = "one of the few places that lay out a table"
)]
pub(super) fn grid(
    ui: &mut Ui,
    id: &str,
    columns: &[TableColumn<'_>],
    visible_rows: usize,
    draw: impl FnOnce(TableBody<'_>),
) -> Option<usize> {
    let mut pressed = None;
    ui.push_id(id, |ui| {
        let available = ui.available_width();
        let least = least_width(ui, columns);
        let weight = columns.iter().map(|column| column.weight).sum::<f32>();
        let overflow = least > available + 0.5;
        let additional = (available - least).max(0.0);
        let draw = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 1.0);
            let around = ui.visuals().table.cell_margin.sum().y;
            let body_height = visible_rows as f32 * (ROW_HEIGHT + around + 1.0);
            let mut builder = TableBuilder::new(ui)
                .id_salt("table")
                .sense(egui::Sense::CLICK)
                .vscroll(visible_rows > 0)
                .max_scroll_height(if visible_rows > 0 {
                    body_height
                } else {
                    f32::INFINITY
                })
                .min_scrolled_height(body_height)
                .auto_shrink([false, true])
                .cell_layout(Layout::left_to_right(Align::Center));
            for column in columns {
                let stretch = if weight > 0.0 {
                    additional * column.weight / weight
                } else {
                    0.0
                };
                builder = builder.column(Column::exact(column.minimum + stretch));
            }
            builder
                .header(ROW_HEIGHT, |mut row| {
                    for (index, column) in columns.iter().enumerate() {
                        row.col(|ui| {
                            if let Title::Sortable(order) = column.title {
                                let title =
                                    table::sortable(ui, &column.label, column.numbers, order);
                                if title.clicked() {
                                    pressed = Some(index);
                                }
                            } else {
                                table::title(ui, &column.label, column.numbers);
                            }
                        });
                    }
                })
                .body(draw);
        };
        if overflow {
            ScrollArea::horizontal()
                .id_salt("columns")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, draw);
        } else {
            draw(ui);
        }
    });
    pressed
}

pub(super) fn cell(ui: &mut Ui, text: impl Into<egui::WidgetText>) {
    ui.add(egui::Label::new(text).truncate());
}

/// The same with the whole text in a tooltip.
pub(super) fn long_cell(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(text).truncate())
        .on_hover_text(text);
}

pub(super) fn metric_card(
    ui: &mut Ui,
    title: &str,
    value: &str,
    color: Color32,
    progress: Option<u8>,
) {
    super::card(ui, |ui| {
        ui.set_min_height(60.0);
        ui.add(
            egui::Label::new(RichText::new(title).color(pal().muted).size(text::CAPTION))
                .truncate(),
        )
        .on_hover_text(title);
        ui.add(
            egui::Label::new(
                RichText::new(value)
                    .color(color)
                    .size(text::HEADING)
                    .strong(),
            )
            .truncate(),
        )
        .on_hover_text(value);
        if let Some(progress) = progress {
            ui.add(
                egui::ProgressBar::new(f32::from(progress) / 100.0)
                    .desired_height(4.0)
                    .desired_width(ui.available_width())
                    .fill(pal().green),
            );
        }
    });
}

pub(super) fn list_item(ui: &mut Ui, text: &str, active: bool) -> egui::Response {
    let font = egui::FontId::proportional(theme::text::BODY);
    let row = ListRow::new().selected(active);
    row.line(ui, text, font, theme::row::PADDING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use egui::{Context, Pos2, RawInput, Rect, Shape};

    #[test]
    fn a_table_is_no_wider_than_its_room() {
        let ctx = Context::default();
        for width in [900.0, 693.5, 460.0] {
            let mut sizes = None;
            for _ in 0..2 {
                let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 300.0));
                let input = RawInput {
                    screen_rect: Some(screen),
                    ..RawInput::default()
                };
                let _ = ctx.run_ui_quiet(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        compact(ui);
                        let room = ui.max_rect().right();
                        let columns = [105.0, 62.0, 59.0, 44.0, 40.0, 63.0]
                            .map(|minimum| TableColumn::new("Column", minimum, 1.0));
                        let _ = grid(ui, "test-table-width", &columns, 0, |mut body| {
                            body.row(ROW_HEIGHT, |mut row| {
                                for _ in 0..columns.len() {
                                    row.col(|ui| cell(ui, "12982"));
                                }
                            });
                        });
                        sizes = Some((ui.min_rect().right(), room));
                    });
                });
            }
            let (used, room) = sizes.expect("a drawn table");
            assert!(used <= room + 0.5, "{used} of {room} at {width} points");
        }
    }

    #[test]
    fn long_cells_preserve_following_columns_when_resizing() {
        let ctx = Context::default();
        for width in [1020.0, 385.0, 720.0, 385.0] {
            let paint = || {
                ctx.run_ui_quiet(
                RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 300.0))), ..RawInput::default() },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        compact(ui);
                        let columns = [
                            TableColumn::new("Index", 115.0, 3.0),
                            TableColumn::new("Documents", 72.0, 1.0),
                            TableColumn::new("Health", 60.0, 1.0),
                        ];
                        let _ = grid(ui, "test-responsive-table", &columns, 0, |mut body| {
                            body.row(ROW_HEIGHT, |mut row| {
                                row.col(|ui| cell(ui, ".ds-elasticsearch-deprecation-default-with-an-exceptionally-long-index-name-000001"));
                                row.col(|ui| cell(ui, "12982"));
                                row.col(|ui| cell(ui, "yellow"));
                            });
                        });
                    });
                },
            )
            };
            let _ = paint();
            let output = paint();
            let text: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Text(text) => Some((
                        text.galley.text(),
                        text.visual_bounding_rect(),
                        clipped.clip_rect,
                    )),
                    _ => None,
                })
                .collect();
            let docs = text
                .iter()
                .find(|(value, _, _)| *value == "12982")
                .expect("documents cell");
            let health = text
                .iter()
                .find(|(value, _, _)| *value == "yellow")
                .expect("last cell");
            assert!(
                docs.1.right() < health.1.left(),
                "overlap at {width} points"
            );
            assert!(
                health.1.right() <= health.2.right(),
                "clipped at {width} points"
            );
        }
    }
}
