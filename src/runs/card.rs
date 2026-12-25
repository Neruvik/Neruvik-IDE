//! The pieces of the editor of run configurations, sized as in the design: cards with rows, links,
//! badges and fields for code.

use crate::preferences::widgets::paint_semibold;
use crate::{Color32, FontId, Frame, RichText, Stroke, Ui, pal};
use egui::{Align, Align2, Layout, Rect, Response, Role, Sense, UiBuilder, WidgetInfo, pos2, vec2};

/// The space between the edge of a card and what is in it.
const PAD: f32 = 16.0;
/// The height of fields and buttons.
pub(crate) const CONTROL: f32 = 32.0;
/// The space above and below a control in its row.
const MARGIN: f32 = 8.0;
pub(super) const RADIUS: f32 = 10.0;

pub(super) fn line() -> Stroke {
    Stroke::new(1.0_f32, pal().line)
}

/// The frame of a card. A red one says that something in it failed.
pub(crate) fn frame(failed: bool) -> Frame {
    let color = if failed { pal().error } else { pal().line };
    Frame::new()
        .fill(pal().rail)
        .stroke(Stroke::new(1.0_f32, color))
        .corner_radius(RADIUS)
}

/// A card with a title, a quieter note on the right, and rows.
pub(super) fn card(ui: &mut Ui, title: &str, note: &str, rows: impl FnOnce(&mut Ui)) {
    frame(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
        let (left, right) = (rect.left_center(), rect.right_center());
        let font = FontId::proportional(13.0);
        let left = left + vec2(PAD, 0.0);
        paint_semibold(ui, left, Align2::LEFT_CENTER, title, font, pal().ink);
        ui.painter().text(
            right - vec2(PAD, 0.0),
            Align2::RIGHT_CENTER,
            note,
            FontId::proportional(12.0),
            pal().muted,
        );
        rows(ui);
    });
    ui.add_space(14.0);
}

fn separator(ui: &Ui, top: Rect) {
    let stroke = Stroke::new(1.0_f32, pal().soft_line);
    ui.painter().hline(top.x_range(), top.top() + 0.5, stroke);
}

/// A row of a card: a label with a hint in its color below it on the left, and controls on the
/// right. They are added from the right edge to the left, and the highest of them has this height.
pub(crate) fn row(
    ui: &mut Ui,
    label: &str,
    hint: Option<(&str, Color32)>,
    height: f32,
    controls: impl FnOnce(&mut Ui),
) {
    let text = if hint.is_some() { 40.0 } else { 16.0 };
    let inner = height.max(text);
    let full = vec2(ui.available_width(), inner + 2.0 * MARGIN);
    let (rect, _) = ui.allocate_exact_size(full, Sense::hover());
    separator(ui, rect);
    let band = rect.shrink2(vec2(PAD, MARGIN));
    let mut right = ui.new_child(
        UiBuilder::new()
            .id_salt(("row-controls", label))
            .max_rect(band)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 10.0;
    controls(&mut right);
    let edge = if right.min_rect().width() > 0.0 {
        right.min_rect().left() - PAD
    } else {
        band.right()
    };
    let text_area = Rect::from_min_max(band.min, pos2(edge, band.bottom()));
    let mut left = ui.new_child(
        UiBuilder::new()
            .id_salt(("row-label", label))
            .max_rect(text_area)
            .layout(Layout::top_down(Align::Min)),
    );
    left.spacing_mut().item_spacing.y = 3.0;
    // A label beside a field of several lines stands at its first one.
    left.add_space((inner.min(text.max(CONTROL)) - text) / 2.0);
    let ink = RichText::new(label).size(13.0).color(pal().ink);
    left.add(egui::Label::new(ink).truncate());
    if let Some((hint, color)) = hint {
        let text = RichText::new(hint).size(12.0).color(color);
        left.add(egui::Label::new(text).truncate());
    }
}

/// A row of a card that draws itself.
pub(super) fn bare_row(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    let full = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(full, Sense::hover());
    separator(ui, rect);
    let mut inner = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(PAD, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    inner.spacing_mut().item_spacing.x = 10.0;
    add(&mut inner);
}

/// How wide the controls of a card are: this much, or half of a narrow card.
pub(crate) fn control_width(ui: &Ui, wide: f32) -> f32 {
    wide.min(ui.available_width() * 0.55)
}

/// A field for code. Several lines make it higher.
pub(super) fn field(
    ui: &mut Ui,
    text: &mut String,
    (width, hint, name): (f32, &str, &str),
    style: Field,
) -> Response {
    let font = if style == Field::Name {
        FontId::proportional(13.0)
    } else {
        FontId::monospace(13.0)
    };
    let edit = if style == Field::Lines {
        let rows = text.split('\n').count().clamp(1, 12);
        egui::TextEdit::multiline(text).desired_rows(rows)
    } else {
        egui::TextEdit::singleline(text).password(style == Field::Secret)
    };
    let edit = edit
        .font(font)
        .margin(egui::Margin::symmetric(12, 8))
        .background_color(pal().card)
        .min_size(vec2(width, CONTROL))
        .desired_width(width - 24.0)
        .hint_text(RichText::new(hint).color(pal().muted));
    let output = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = CONTROL;
            ui.add(edit)
        })
        .inner;
    let id = output.id;
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_label(name.to_owned()));
    output
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    /// A name for people.
    Name,
    Code,
    /// Code that may have several lines.
    Lines,
    Secret,
}

/// The height of a field with this many lines of text.
pub(super) fn lines_height(ui: &Ui, text: &str) -> f32 {
    let font = FontId::monospace(13.0);
    let height = ui.fonts_mut(|fonts| fonts.row_height(&font));
    let rows = text.split('\n').count().clamp(1, 12) as f32;
    (rows * height + 16.0).max(CONTROL)
}

/// Text in the accent color that does something.
pub(super) fn link(ui: &mut Ui, text: &str) -> Response {
    let font = FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, pal().accent);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), text));
    ui.painter().galley(rect.min, galley, pal().accent);
    if response.hovered() || response.has_focus() {
        let stroke = Stroke::new(1.0_f32, pal().accent);
        ui.painter().hline(rect.x_range(), rect.bottom(), stroke);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small quiet button with one character.
pub(crate) fn glyph(ui: &mut Ui, text: &str, name: &str, chosen: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, name));
    if chosen {
        ui.painter().rect_filled(rect, 6.0, pal().active);
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, pal().hover);
    }
    let ink = if chosen {
        pal().active_ink
    } else {
        pal().muted
    };
    let font = FontId::proportional(13.0);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, font, ink);
    response.on_hover_text(name)
}

/// The letters of a kind of target in a square.
pub(super) fn badge(ui: &Ui, rect: Rect, letters: &str, bright: bool) {
    let (fill, ink) = if bright {
        (pal().accent_line, pal().ink)
    } else {
        (pal().card, pal().muted)
    };
    ui.painter()
        .rect(rect, 7.0, fill, line(), egui::StrokeKind::Inside);
    let font = FontId::proportional(13.0);
    paint_semibold(ui, rect.center(), Align2::CENTER_CENTER, letters, font, ink);
}

/// The caption over a list or a group of cards.
pub(super) fn group_caption(ui: &mut Ui, text: &str) {
    let format = egui::TextFormat {
        font_id: FontId::proportional(11.0),
        extra_letter_spacing: 0.8,
        color: pal().muted,
        ..Default::default()
    };
    let job = egui::text::LayoutJob::single_section(text.to_owned(), format);
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, text));
    let painter = ui.painter();
    painter.galley(rect.min, std::sync::Arc::clone(&galley), pal().muted);
    painter.galley(rect.min + vec2(0.4, 0.0), galley, pal().muted);
}

/// The colored dot of a state.
pub(super) fn dot(ui: &Ui, center: egui::Pos2, color: Color32) {
    ui.painter().circle_filled(center, 4.0, color);
}

/// The main button of a page.
pub(super) fn primary(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(14.0, 0.0);
        let button = egui::Button::new(RichText::new(text).size(13.0)).min_size(vec2(0.0, CONTROL));
        ui.add_enabled(enabled, crate::theme::primary(button))
    })
    .inner
}
