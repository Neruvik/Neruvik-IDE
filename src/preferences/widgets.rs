//! The pieces of the settings view, sized as in the design: rows with a label on the left and a
//! control on the right, toggles, segmented choices, drop-downs, fields and notes.

use crate::{Color32, FontId, Frame, RichText, Stroke, Ui, pal};
use egui::{Align, Layout, Rect, Response, Role, Sense, UiBuilder, WidgetInfo, pos2, vec2};

/// The width of the settings column: rows, previews and notes all end there.
pub(crate) const COLUMN: f32 = 820.0;

/// The least width in which a setting has room beside its description.
pub(crate) const NARROWEST: f32 = 460.0;
/// The height of fields, drop-downs, buttons and segmented choices.
const CONTROL: f32 = 32.0;
/// The space between the label of a row and its control.
const GAP: f32 = 24.0;

/// The tint a pointer over a flat item leaves on it.
pub(crate) fn hover_fill() -> Color32 {
    pal().hover
}

/// The stroke of the outline of a field, a button or a note.
fn outline() -> Stroke {
    Stroke::new(1.0_f32, pal().line)
}

/// The breadcrumbs, the title and the subtitle on top of a page.
pub(crate) fn page_header(ui: &mut Ui, crumbs: &[String], title: &str, subtitle: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (index, crumb) in crumbs.iter().enumerate() {
                if index > 0 {
                    ui.label(RichText::new("›").size(12.0).color(pal().muted));
                }
                let last = index + 1 == crumbs.len();
                let ink = if last { pal().ink } else { pal().muted };
                ui.label(RichText::new(crumb).size(12.0).color(ink));
            }
        });
        let galley =
            ui.painter()
                .layout_no_wrap(title.to_owned(), FontId::proportional(20.0), pal().ink);
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
        paint_semibold(
            ui,
            rect.left_top(),
            egui::Align2::LEFT_TOP,
            title,
            FontId::proportional(20.0),
            pal().ink,
        );
        ui.label(RichText::new(subtitle).size(13.0).color(pal().muted));
    });
}

/// Text in a heavier weight than the fonts here have: drawn twice, a fraction of a point apart.
pub(crate) fn paint_semibold(
    ui: &Ui,
    pos: egui::Pos2,
    anchor: egui::Align2,
    text: &str,
    font: FontId,
    color: Color32,
) {
    ui.painter().text(pos, anchor, text, font.clone(), color);
    ui.painter()
        .text(pos + vec2(0.5, 0.0), anchor, text, font, color);
}

/// The second line of a row.
#[derive(Clone, Copy)]
pub(crate) struct Hint<'a> {
    text: &'a str,
    /// The dot of a state in front of the text.
    dot: Option<Color32>,
    /// It stays on one line. The whole text shows under the pointer.
    single: bool,
}

impl<'a> Hint<'a> {
    pub(crate) fn quiet(text: &'a str) -> Self {
        Self {
            text,
            dot: None,
            single: true,
        }
    }

    pub(crate) fn state(text: &'a str, color: Color32) -> Self {
        Self {
            dot: Some(color),
            ..Self::quiet(text)
        }
    }

    fn show(self, ui: &mut Ui) {
        let ink = pal().muted;
        let label = egui::Label::new(RichText::new(self.text).size(12.0).color(ink));
        let label = if self.single { label.truncate() } else { label };
        let Some(color) = self.dot else {
            ui.add(label);
            return;
        };
        ui.spacing_mut().interact_size.y = 15.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, color);
            ui.add(label);
        });
    }
}

/// A row: the label (and a quieter hint under it) on the left, the controls on the right and a
/// line below.
///
/// `controls` add from the right edge to the left, so the last control on the screen comes
/// first. `control_height` is the height of the tallest of them.
pub(crate) fn setting_row(
    ui: &mut Ui,
    label: &str,
    hint: Option<&str>,
    control_height: f32,
    controls: impl FnOnce(&mut Ui),
) {
    let hint = hint.map(|text| Hint {
        single: false,
        ..Hint::quiet(text)
    });
    hint_row(ui, label, hint, control_height, controls);
}

/// A [`setting_row`] with a second line that says more than plain text.
pub(crate) fn hint_row(
    ui: &mut Ui,
    label: &str,
    hint: Option<Hint<'_>>,
    control_height: f32,
    controls: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width().min(COLUMN);
    let text_height = if hint.is_some() { 35.0 } else { 16.0 };
    let inner = control_height.max(text_height);
    let (rect, _) = ui.allocate_exact_size(vec2(width, inner + 25.0), Sense::hover());
    let band = Rect::from_min_size(rect.min + vec2(0.0, 12.0), vec2(width, inner));
    let mut right = ui.new_child(
        UiBuilder::new()
            .id_salt(("setting-controls", label))
            .max_rect(band)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 8.0;
    controls(&mut right);
    let used = right.min_rect();
    let right_edge = if used.width() > 0.0 {
        used.left() - GAP
    } else {
        band.right()
    };
    let text = Rect::from_min_max(
        band.min,
        pos2(right_edge.max(band.left() + 80.0), band.bottom()),
    );
    let mut left = ui.new_child(
        UiBuilder::new()
            .id_salt(("setting-label", label))
            .max_rect(text)
            .layout(Layout::top_down(Align::Min)),
    );
    left.spacing_mut().item_spacing.y = 4.0;
    left.add_space((inner - text_height) / 2.0);
    left.label(RichText::new(label).size(13.0).color(pal().ink));
    if let Some(hint) = hint {
        hint.show(&mut left);
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, pal().soft_line),
    );
}

/// A switch, 40 by 22: the accent when on, the line color when off.
pub(crate) fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, label));
    let (track, knob, x) = if *on {
        (pal().accent, pal().on_accent, rect.right() - 11.0)
    } else {
        (pal().line, pal().muted, rect.left() + 11.0)
    };
    ui.painter().rect_filled(rect, 11.0, track);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 8.0, knob);
    if response.has_focus() {
        let stroke = Stroke::new(1.0_f32, pal().accent);
        ui.painter()
            .rect_stroke(rect.expand(2.0), 13.0, stroke, egui::StrokeKind::Outside);
    }
    response
}

/// The frame around choices side by side.
pub(crate) fn segment_frame(ui: &Ui, frame: Rect) {
    ui.painter()
        .rect(frame, 8.0, pal().rail, outline(), egui::StrokeKind::Inside);
}

/// One of the choices in a [`segment_frame`]. `name` is what assistive technology reads.
pub(crate) fn segment(ui: &Ui, rect: Rect, text: &str, name: &str, selected: bool) -> Response {
    let response = ui.interact(rect, ui.scope_id().with(("option", text)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
    paint_segment(ui, rect, text, selected, response.hovered());
    response
}

/// Draws one of the choices in a [`segment_frame`].
pub(crate) fn paint_segment(ui: &Ui, rect: Rect, text: &str, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(rect, 6.0, pal().active);
    } else if hovered {
        ui.painter().rect_filled(rect, 6.0, hover_fill());
    }
    let (center, anchor) = (rect.center(), egui::Align2::CENTER_CENTER);
    let font = FontId::proportional(13.0);
    if selected {
        paint_semibold(ui, center, anchor, text, font, pal().active_ink);
    } else {
        ui.painter().text(center, anchor, text, font, pal().muted);
    }
}

/// Choices side by side in one frame, the chosen one filled. True when the choice changed.
pub(crate) fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, String)],
) -> bool {
    let font = FontId::proportional(13.0);
    let sizes: Vec<_> = options
        .iter()
        .map(|(_, text)| {
            ui.painter()
                .layout_no_wrap(text.clone(), font.clone(), pal().ink)
                .size()
                .x
                + 28.0
        })
        .collect();
    let width = sizes.iter().sum::<f32>() + 2.0 * (sizes.len() as f32 - 1.0) + 8.0;
    let (frame, _) = ui.allocate_exact_size(vec2(width, CONTROL), Sense::hover());
    segment_frame(ui, frame);
    let mut changed = false;
    let mut x = frame.left() + 4.0;
    for ((option, text), width) in options.iter().zip(sizes) {
        let rect = Rect::from_min_size(pos2(x, frame.top() + 3.0), vec2(width, CONTROL - 6.0));
        x += width + 2.0;
        let selected = *value == *option;
        if segment(ui, rect, text, text, selected).clicked() && !selected {
            *value = *option;
            changed = true;
        }
    }
    changed
}

/// A drop-down: a field with the chosen text and a chevron.
pub(crate) fn dropdown<R>(
    ui: &mut Ui,
    id: &str,
    selected: &str,
    width: f32,
    choices: impl FnOnce(&mut Ui) -> R,
) -> Response {
    dropdown_with(ui, id, selected, (width, true), choices)
}

/// A drop-down that leaves out the chevron when something else is drawn in its place.
pub(crate) fn dropdown_with<R>(
    ui: &mut Ui,
    id: &str,
    selected: &str,
    (width, chevron): (f32, bool),
    choices: impl FnOnce(&mut Ui) -> R,
) -> Response {
    ui.scope(|ui| {
        let spacing = ui.spacing_mut();
        spacing.interact_size.y = CONTROL;
        spacing.button_padding = vec2(12.0, 0.0);
        egui::ComboBox::from_id_salt(id)
            .selected_text(RichText::new(selected).size(13.0).color(pal().ink))
            .width(width)
            .icon(move |ui, rect, _, _| {
                if chevron {
                    paint_chevron(ui, rect.center(), pal().muted);
                }
            })
            .show_ui(ui, choices)
            .response
    })
    .inner
}

/// A small chevron pointing down.
pub(crate) fn paint_chevron(ui: &Ui, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    ui.painter()
        .line_segment([center + vec2(-3.5, -1.5), center + vec2(0.0, 2.0)], stroke);
    ui.painter()
        .line_segment([center + vec2(0.0, 2.0), center + vec2(3.5, -1.5)], stroke);
}

/// A button 32 high: the field's fill, the line around it and the text in the middle.
pub(crate) fn button(ui: &mut Ui, text: &str) -> Response {
    ui.scope(|ui| {
        let spacing = ui.spacing_mut();
        spacing.button_padding = vec2(14.0, 0.0);
        spacing.interact_size.y = CONTROL;
        ui.add(egui::Button::new(
            RichText::new(text).size(13.0).color(pal().ink),
        ))
    })
    .inner
}

/// A one-line text field 32 high and `width` wide.
pub(crate) fn text_field(ui: &mut Ui, text: &mut String, width: f32, hint: &str) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = CONTROL;
        ui.add(
            egui::TextEdit::singleline(text)
                .font(FontId::proportional(13.0))
                .margin(egui::Margin::symmetric(12, 8))
                .min_size(vec2(width, CONTROL))
                .desired_width(width)
                .hint_text(RichText::new(hint).color(pal().muted)),
        )
    })
    .inner
}

/// A password field like [`text_field`].
pub(crate) fn password_field(ui: &mut Ui, text: &mut String, width: f32, hint: &str) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = CONTROL;
        ui.add(
            egui::TextEdit::singleline(text)
                .password(true)
                .font(FontId::proportional(13.0))
                .margin(egui::Margin::symmetric(12, 8))
                .min_size(vec2(width, CONTROL))
                .desired_width(width)
                .hint_text(RichText::new(hint).color(pal().muted)),
        )
    })
    .inner
}

/// How a number field looks and what it accepts.
pub(crate) struct Number<'a, T> {
    pub id: &'a str,
    pub min: T,
    pub max: T,
    /// Digits after the decimal point when the field shows the value.
    pub decimals: usize,
    /// Shown after the number while the field is not being typed in.
    pub suffix: &'a str,
    pub width: f32,
    /// The space between the edge of the field and its text.
    pub pad: i8,
}

/// A number in a field. Returns the response of the field, and whether the value changed by
/// typing. Text that is not a number leaves the value as it was; a number outside the range
/// is moved into it.
pub(crate) fn number_field<T>(ui: &mut Ui, spec: &Number<'_, T>, value: &mut T) -> (Response, bool)
where
    T: Copy + PartialOrd + std::fmt::Display + std::str::FromStr,
{
    let key = ui.scope_id().with(("number-field", spec.id));
    let editing = ui.memory(|memory| memory.has_focus(key));
    let digits = spec.decimals;
    let mut text = if editing {
        ui.data(|data| data.get_temp::<String>(key))
            .unwrap_or_else(|| format!("{value:.digits$}"))
    } else {
        format!("{value:.digits$}{}", spec.suffix)
    };
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = CONTROL;
            ui.add(
                egui::TextEdit::singleline(&mut text)
                    .id(key)
                    .font(FontId::proportional(13.0))
                    .margin(egui::Margin::symmetric(spec.pad, 8))
                    .min_size(vec2(spec.width, CONTROL))
                    .desired_width(spec.width),
            )
        })
        .inner;
    let mut changed = false;
    if response.changed()
        && let Ok(mut parsed) = text.trim().replace(',', ".").parse::<T>()
    {
        if parsed < spec.min {
            parsed = spec.min;
        } else if parsed > spec.max {
            parsed = spec.max;
        }
        changed = parsed != *value;
        *value = parsed;
    }
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(key, text));
    } else {
        ui.data_mut(|data| data.remove_temp::<String>(key));
    }
    (response, changed)
}

/// A slider 160 wide with a 16 point handle. True when it moved.
pub(crate) fn slider(
    ui: &mut Ui,
    id: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(160.0, 22.0), Sense::click_and_drag());
    let (low, high) = (*range.start(), *range.end());
    let track = Rect::from_min_size(
        pos2(rect.left() + 8.0, rect.center().y - 2.0),
        vec2(rect.width() - 16.0, 4.0),
    );
    let mut changed = false;
    if let Some(pointer) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let fraction = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let next = (low + fraction * (high - low)).round();
        changed = (next - *value).abs() > f32::EPSILON;
        *value = next;
    }
    response.widget_info(|| WidgetInfo::slider(true, f64::from(*value), id));
    let fraction = ((*value - low) / (high - low)).clamp(0.0, 1.0);
    let knob = pos2(track.left() + fraction * track.width(), rect.center().y);
    ui.painter().rect_filled(track, 2.0, pal().line);
    ui.painter().rect_filled(
        Rect::from_min_max(track.min, pos2(knob.x, track.bottom())),
        2.0,
        pal().accent,
    );
    ui.painter().circle_filled(knob, 8.0, pal().accent);
    changed
}

/// A note: an information mark and the text, in a frame on the inset color.
pub(crate) fn note(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(pal().rail)
        .stroke(outline())
        .corner_radius(8.0)
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(COLUMN - 28.0));
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_info(ui, rect.center(), pal().muted);
                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(pal().muted)).wrap());
            });
        });
}

/// A circle with an "i".
fn paint_info(ui: &Ui, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.3_f32, color);
    ui.painter().circle_stroke(center, 6.5, stroke);
    ui.painter()
        .line_segment([center + vec2(0.0, -0.5), center + vec2(0.0, 2.8)], stroke);
    ui.painter()
        .circle_filled(center + vec2(0.0, -2.8), 0.9, color);
}

/// A block on the inset color with an outline, such as the path of the project.
pub(crate) fn inset_block(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(pal().rail)
        .stroke(outline())
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(COLUMN - 28.0));
            add(ui);
        });
}
