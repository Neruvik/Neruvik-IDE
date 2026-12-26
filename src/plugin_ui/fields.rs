//! Draws the rows of a settings form that a plugin describes. The forms of run targets and the
//! panels of plugins share it, so that all of them look and behave the same.
//!
//! Nothing here keeps a value: [`Rows`] is what is shown, and an [`Edit`] is what the person did.

use crate::preferences::widgets::{
    NARROWEST, button, dropdown_with, paint_chevron, paint_segment, segment_frame, toggle,
};
use crate::runs::card::{CONTROL, control_width, glyph, row};
use crate::{FontId, RichText, Stroke, Ui, pal};
use egui::{Align, EventFilter, Key, Layout, Popup, Rect, Response, Role, Sense, UiBuilder};
use egui::{WidgetInfo, pos2, vec2};
use neruvik_plugin_api::ui::{
    Choice, Control, ControlKind, Field, Input, Options, Pick, Section, View,
};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The width of one field, and of the two that share a row.
const FIELD: f32 = 320.0;
const LAST: f32 = 300.0;
const SHORT: f32 = 110.0;
/// The space between controls of a row, and between a path and its button.
const GAP: f32 = 10.0;
const PICK_GAP: f32 = 12.0;
/// The room for the chevron or the cross at the end of a field.
const END: i8 = 28;
/// How long the person has to stop typing before the plugin hears of it.
pub(crate) const TYPING: f64 = 0.5;
/// What a secret that is set looks like.
const DOTS: &str = "••••••••••••";

/// What is known about a secret. It has no `Debug`, so that a typed one does not get into a
/// message.
#[derive(Clone, Default, PartialEq)]
pub(crate) enum SecretState {
    #[default]
    Unset,
    /// Kept in the credential store.
    Set,
    /// Typed and not saved. `kept` when it replaces another one.
    Typed { text: String, kept: bool },
    /// Removed when the form is saved.
    Removed,
}

/// What the person did with a field.
#[derive(Clone, PartialEq)]
pub(crate) enum Edit {
    /// It has another value. `typing` when more keys may follow.
    Value {
        field: String,
        value: String,
        typing: bool,
    },
    /// The focus left a field for text.
    Left(String),
    Secret(String, SecretEdit),
    Click(String),
    /// A path is to be picked in a dialog.
    Pick(String, Pick),
}

/// It has no `Debug` for the same reason as [`SecretState`].
#[derive(Clone, PartialEq)]
pub(crate) enum SecretEdit {
    Typed(String),
    /// Forget what was typed.
    Keep,
    Remove,
}

/// The labels of options, by field and value. An answer without the options, such as one that
/// still reads them, does not turn the name of the chosen one into its value.
#[derive(Clone, Default)]
pub(crate) struct Labels(BTreeMap<(String, String), String>);

impl Labels {
    pub(crate) fn learn(&mut self, view: &View) {
        for control in view.controls() {
            let Some(Input::Select { options, .. }) = control.field().map(|field| &field.input)
            else {
                continue;
            };
            for option in options.iter().filter(|option| !option.label.is_empty()) {
                let key = (control.id.clone(), option.value.clone());
                self.0.insert(key, option.label.clone());
            }
        }
    }

    fn get<'a>(&'a self, field: &str, value: &'a str) -> &'a str {
        let key = (field.to_owned(), value.to_owned());
        self.0.get(&key).map_or(value, String::as_str)
    }
}

/// A run target to choose.
pub(crate) struct Offered {
    pub id: String,
    pub label: String,
    /// Why it cannot be chosen.
    pub refused: Option<String>,
}

/// A form as it is shown.
pub(crate) struct Rows<'a> {
    /// The same for the same form, so that its fields keep the focus and the caret.
    pub id: egui::Id,
    /// The values that the person or the plugin gave. Other fields show their initial value.
    pub values: &'a BTreeMap<String, String>,
    pub labels: &'a Labels,
    pub secrets: BTreeMap<String, SecretState>,
    /// The run targets to choose from, as IDs with names. The first one is this computer.
    pub targets: &'a [Offered],
    /// Options that are not known yet will come.
    pub loading: bool,
    /// Whether buttons can be clicked.
    pub enabled: bool,
}

/// A control as a field: what plugins could describe before there were fields becomes one too.
fn field_of<'c>(control: &'c Control, title: &str, secret: bool) -> Option<Cow<'c, Field>> {
    let input = match &control.kind {
        ControlKind::Field(field) => return Some(Cow::Borrowed(field)),
        ControlKind::Text { hint, .. } if secret => Input::Secret { hint: hint.clone() },
        ControlKind::Text {
            hint,
            rows,
            initial,
        } => Input::Text {
            initial: initial.clone(),
            hint: hint.clone(),
            rows: *rows,
        },
        ControlKind::Select { options, initial } => Input::Select {
            initial: initial.clone(),
            options: options
                .iter()
                .map(|value| Choice {
                    value: value.clone(),
                    label: String::new(),
                })
                .collect(),
            state: Options::Ready,
            editable: false,
        },
        ControlKind::Button { label } => Input::Button {
            text: label.clone(),
        },
        ControlKind::Region { .. } | ControlKind::Tabs { .. } => return None,
    };
    let label = if title.is_empty() { &control.id } else { title };
    Some(Cow::Owned(Field {
        label: label.to_owned(),
        description: String::new(),
        error: String::new(),
        refresh: true,
        input,
    }))
}

/// Whether a change of the control asks the plugin for the form again. Controls from before
/// there were fields always did in the form of a run target.
pub(crate) fn asks(view: &View, id: &str) -> bool {
    view.controls()
        .find(|control| control.id == id)
        .is_some_and(|control| control.field().is_none_or(|field| field.refresh))
}

/// The text below the label of a row and whether it is an error: that of the plugin, why the
/// options are not there, or the description.
fn hint(fields: &[(&str, Cow<'_, Field>)], rows: &Rows<'_>) -> Option<(String, bool)> {
    let errors = fields.iter().map(|(_, field)| field.error.as_str());
    let errors: Vec<_> = errors.filter(|error| !error.is_empty()).collect();
    if !errors.is_empty() {
        return Some((errors.join(" "), true));
    }
    let gone = fields.iter().find_map(|(id, field)| {
        // One that is empty on purpose needs no list.
        let chosen = rows.value(id, field).is_empty()
            && matches!(&field.input, Input::Select { options, state: Options::Loading, .. }
                if options.iter().any(|option| option.value.is_empty()));
        rows.gone(id, field).filter(|_| !chosen)
    });
    if let Some(gone) = gone {
        return Some((gone, false));
    }
    let texts = fields.iter().map(|(_, field)| field.description.as_str());
    let texts: Vec<_> = texts.filter(|text| !text.is_empty()).collect();
    (!texts.is_empty()).then(|| (texts.join(" "), false))
}

/// The width of the choices side by side.
fn segments(ui: &Ui, options: &[Choice]) -> Vec<f32> {
    let font = FontId::proportional(13.0);
    let width = |option: &Choice| {
        let text = option.shown().to_owned();
        let galley = ui.painter().layout_no_wrap(text, font.clone(), pal().ink);
        galley.size().x + 28.0
    };
    options.iter().map(width).collect()
}

fn frame_width(segments: &[f32]) -> f32 {
    segments.iter().sum::<f32>() + 2.0 * (segments.len() as f32 - 1.0) + 8.0
}

fn button_width(ui: &Ui, text: &str) -> f32 {
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, pal().ink);
    galley.size().x + 28.0
}

/// What assistive technology reads about a field besides its value.
fn describe(ui: &Ui, id: egui::Id, field: &Field, more: &str) {
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_label(field.label.clone());
        let text = if field.error.is_empty() {
            &field.description
        } else {
            node.set_invalid(egui::accesskit::Invalid::True);
            &field.error
        };
        let text = [text.as_str(), more].join(" ");
        if !text.trim().is_empty() {
            node.set_description(text.trim());
        }
    });
}

/// Draws the outline of fields in the color of errors.
fn redden(ui: &mut Ui, field: &Field) {
    if field.error.is_empty() {
        return;
    }
    let stroke = Stroke::new(1.0_f32, pal().error);
    let visuals = ui.visuals_mut();
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.bg_stroke = stroke;
    }
    visuals.selection.stroke = stroke;
}

/// A field for text in the look of the design.
struct Line<'a> {
    id: egui::Id,
    hint: RichText,
    width: f32,
    rows: usize,
    /// The room at the right edge for something else.
    end: i8,
    code: bool,
    secret: bool,
    field: &'a Field,
}

impl Line<'_> {
    fn show(self, ui: &mut Ui, text: &mut String) -> Response {
        let font = if self.code {
            FontId::monospace(13.0)
        } else {
            FontId::proportional(13.0)
        };
        let edit = if self.rows > 1 {
            let lines = text.split('\n').count();
            egui::TextEdit::multiline(text).desired_rows(self.rows.max(lines.min(24)))
        } else {
            egui::TextEdit::singleline(text).password(self.secret)
        };
        let margin = egui::Margin {
            left: 12,
            right: self.end.max(12),
            top: 8,
            bottom: 8,
        };
        let edit = edit
            .id(self.id)
            .font(font)
            .margin(margin)
            .background_color(pal().card)
            .min_size(vec2(self.width, CONTROL))
            .desired_width(self.width - f32::from(margin.left) - f32::from(margin.right))
            .hint_text(self.hint);
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = CONTROL;
            redden(ui, self.field);
            ui.add(edit)
        })
        .inner
    }
}

fn typed(edits: &mut Vec<Edit>, response: &Response, id: &str, value: String) {
    if response.changed() {
        edits.push(Edit::Value {
            field: id.to_owned(),
            value,
            typing: true,
        });
    }
    if response.lost_focus() {
        edits.push(Edit::Left(id.to_owned()));
    }
}

impl Rows<'_> {
    /// Draws one section as a row: its title or the label of its field, and the controls.
    /// `secret` tells which text controls from before there were fields hide what is typed.
    pub(crate) fn show(
        &self,
        ui: &mut Ui,
        section: &Section,
        secret: impl Fn(&str) -> bool,
    ) -> Vec<Edit> {
        let mut edits = Vec::new();
        let fields: Vec<(&str, Cow<'_, Field>)> = section
            .controls
            .iter()
            .filter_map(|control| {
                let field = field_of(control, &section.title, secret(&control.id))?;
                Some((control.id.as_str(), field))
            })
            .collect();
        let Some((_, first)) = fields.first() else {
            return edits;
        };
        let label = if section.title.is_empty() {
            &first.label
        } else {
            &section.title
        };
        let height = fields
            .iter()
            .map(|(id, field)| self.height(ui, id, field))
            .fold(CONTROL, f32::max);
        let hint = hint(&fields, self);
        let hint = hint.as_ref().map(|(text, error)| {
            let color = if *error { pal().error } else { pal().muted };
            (text.as_str(), color)
        });
        if ui.available_width() < NARROWEST {
            stacked(ui, label, hint, |ui| {
                let widths = Self::widths(ui, &fields, true);
                let area = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
                self.controls(ui, (&section.id, area), &fields, &widths, &mut edits);
            });
        } else {
            row(ui, label, hint, height, |ui| {
                let widths = Self::widths(ui, &fields, false);
                let total = widths.iter().sum::<f32>() + GAP * (widths.len() as f32 - 1.0);
                let band = ui.max_rect();
                let left = pos2(band.right() - total, band.top());
                let area = Rect::from_min_max(left, band.max);
                self.controls(ui, (&section.id, area), &fields, &widths, &mut edits);
            });
        }
        edits
    }

    /// The controls of a row from the left to the right, so that Tab goes the same way. Their IDs
    /// do not depend on what is above, so that a field keeps the focus when the form changes.
    fn controls(
        &self,
        ui: &mut Ui,
        (section, area): (&str, Rect),
        fields: &[(&str, Cow<'_, Field>)],
        widths: &[f32],
        edits: &mut Vec<Edit>,
    ) {
        let builder = UiBuilder::new()
            .scope_id(self.id.with(section))
            .max_rect(area)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for ((id, field), width) in fields.iter().zip(widths) {
                let name = self.id.with(("field", *id));
                ui.scope_builder(UiBuilder::new().scope_id(name), |ui| {
                    self.control(ui, (id, name), field, *width, edits);
                });
            }
        });
    }

    fn value(&self, id: &str, field: &Field) -> String {
        self.values
            .get(id)
            .cloned()
            .or_else(|| field.input.initial())
            .unwrap_or_default()
    }

    fn height(&self, ui: &Ui, id: &str, field: &Field) -> f32 {
        match field.input {
            Input::Text { rows, .. } if rows > 1 => {
                let lines = self.value(id, field).split('\n').count();
                let font = FontId::monospace(13.0);
                let line = ui.fonts_mut(|fonts| fonts.row_height(&font));
                usize::from(rows).max(lines.min(24)) as f32 * line + 16.0
            }
            _ => CONTROL,
        }
    }

    /// The widths of the controls: one field is wide, and of two the first one is short.
    /// `whole` gives them all the room there is.
    fn widths(ui: &Ui, fields: &[(&str, Cow<'_, Field>)], whole: bool) -> Vec<f32> {
        let wide = |field: &Field| {
            !matches!(
                field.input,
                Input::Button { .. } | Input::Switch { .. } | Input::Choice { .. }
            )
        };
        let count = fields.iter().filter(|(_, field)| wide(field)).count();
        let last = fields.iter().rposition(|(_, field)| wide(field));
        let room = if whole { 1.0 } else { 0.75 };
        let limit = if whole {
            ui.available_width() - GAP * (fields.len() as f32 - 1.0)
        } else {
            control_width(ui, if count > 1 { SHORT + LAST } else { FIELD })
        };
        fields
            .iter()
            .enumerate()
            .map(|(index, (_, field))| match &field.input {
                Input::Button { text } => button_width(ui, text),
                Input::Switch { .. } => 40.0,
                Input::Choice { options, .. } => {
                    let width = frame_width(&segments(ui, options));
                    // Without room for all of them it is a list.
                    if width > ui.available_width() * room {
                        limit
                    } else {
                        width
                    }
                }
                _ if count == 1 => limit,
                _ if whole => limit / count as f32,
                _ if last == Some(index) => limit * LAST / (SHORT + LAST),
                _ => limit * SHORT / (SHORT + LAST),
            })
            .collect()
    }

    fn control(
        &self,
        ui: &mut Ui,
        (id, name): (&str, egui::Id),
        field: &Field,
        width: f32,
        edits: &mut Vec<Edit>,
    ) {
        let mut value = self.value(id, field);
        let line = |hint: &str, end: i8| Line {
            id: name.with("text"),
            hint: RichText::new(hint).color(pal().muted),
            width,
            rows: 1,
            end,
            code: true,
            secret: false,
            field,
        };
        let picked = match &field.input {
            Input::Text { hint, rows, .. } => {
                let line = Line {
                    rows: usize::from(*rows),
                    ..line(hint, 0)
                };
                let response = line.show(ui, &mut value);
                describe(ui, response.id, field, "");
                typed(edits, &response, id, value);
                None
            }
            Input::Path { hint, pick, .. } => {
                let text = t!("fields.pick");
                let line = Line {
                    width: width - PICK_GAP - button_width(ui, &text),
                    ..line(hint, 0)
                };
                let response = line.show(ui, &mut value);
                describe(ui, response.id, field, "");
                typed(edits, &response, id, value);
                ui.add_space(PICK_GAP - GAP);
                let response = button(ui, &text);
                let label = t!("fields.pick_named", field = field.label);
                ui.ctx()
                    .accesskit_node_builder(response.id, |node| node.set_label(&*label));
                if response.clicked() {
                    edits.push(Edit::Pick(id.to_owned(), *pick));
                }
                None
            }
            Input::Secret { hint } => {
                self.secret(ui, id, &line(hint, END), edits);
                None
            }
            Input::Switch { .. } => {
                let mut on = value == "true";
                let response = toggle(ui, &mut on, &field.label);
                describe(ui, response.id, field, "");
                response.changed().then(|| on.to_string())
            }
            Input::Choice { options, .. } => {
                let segments = segments(ui, options);
                if frame_width(&segments) > width + 0.5 {
                    self.list(ui, (id, field), &value, options, width)
                } else {
                    choose(ui, field, &value, options, &segments)
                }
            }
            Input::Select {
                options,
                editable: false,
                ..
            } => self.list(ui, (id, field), &value, options, width),
            Input::Select { options, .. } => {
                let line = Line {
                    code: false,
                    ..line("", END)
                };
                let before = value.clone();
                let response = line.show(ui, &mut value);
                let more = self.gone(id, field).unwrap_or_default();
                describe(ui, response.id, field, &more);
                typed(edits, &response, id, value);
                self.open_list(ui, response.rect, (id, field), &before, options)
            }
            Input::Target { .. } => {
                let choice = |target: &Offered| Choice {
                    value: target.id.clone(),
                    label: match &target.refused {
                        Some(reason) => format!("{} ({reason})", target.label),
                        None => target.label.clone(),
                    },
                };
                let mut options: Vec<Choice> = self.targets.iter().map(choice).collect();
                if !options.iter().any(|option| option.value == value) {
                    options.push(Choice {
                        value: value.clone(),
                        label: t!("runs.where.missing").into_owned(),
                    });
                }
                self.list(ui, (id, field), &value, &options, width)
            }
            Input::Button { text } => {
                let response = ui.add_enabled_ui(self.enabled, |ui| button(ui, text)).inner;
                if response.clicked() {
                    edits.push(Edit::Click(id.to_owned()));
                }
                None
            }
        };
        if let Some(picked) = picked.filter(|picked| *picked != self.value(id, field)) {
            edits.push(Edit::Value {
                field: id.to_owned(),
                value: picked,
                typing: false,
            });
        }
    }

    /// The options of a select will come.
    fn waits(&self, field: &Field) -> bool {
        let loading = matches!(
            field.input,
            Input::Select {
                state: Options::Loading,
                ..
            }
        );
        self.loading && loading
    }

    /// Why the options of a select are not there.
    fn gone(&self, id: &str, field: &Field) -> Option<String> {
        let Input::Select { state, .. } = &field.input else {
            return None;
        };
        match state {
            Options::Failed(message) => Some(message.clone()),
            // Nobody reads them any more, for example because the way to the target is broken.
            Options::Loading if !self.loading => {
                let text = if self.value(id, field).is_empty() {
                    t!("fields.unavailable")
                } else {
                    t!("fields.unavailable.kept")
                };
                Some(text.into_owned())
            }
            _ => None,
        }
    }

    /// A drop-down. A value that is not among the options stays and is shown.
    fn list(
        &self,
        ui: &mut Ui,
        (id, field): (&str, &Field),
        value: &str,
        options: &[Choice],
        width: f32,
    ) -> Option<String> {
        let known = options.iter().find(|option| option.value == value);
        let waits = self.waits(field);
        let shown = match known {
            Some(option) => option.shown().to_owned(),
            None if value.is_empty() && waits => t!("fields.loading").into_owned(),
            None => self.labels.get(id, value).to_owned(),
        };
        let mut picked = None;
        let response = ui
            .scope(|ui| {
                redden(ui, field);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                let show = |ui: &mut Ui| picked = self.options(ui, (id, field), value, options);
                dropdown_with(ui, "list", &shown, (width, !waits), show)
            })
            .inner;
        let more = if waits {
            t!("fields.loading").into_owned()
        } else {
            self.gone(id, field).unwrap_or_default()
        };
        describe(ui, response.id, field, &more);
        if waits {
            spin(ui, response.rect);
        }
        picked
    }

    /// The chevron at the end of a field that can also be typed in.
    fn open_list(
        &self,
        ui: &mut Ui,
        text: Rect,
        (id, field): (&str, &Field),
        value: &str,
        options: &[Choice],
    ) -> Option<String> {
        let area = Rect::from_min_max(pos2(text.right() - f32::from(END), text.top()), text.max);
        let response = ui.interact(area, ui.scope_id().with("open"), Sense::click());
        let label = t!("fields.open_list", field = field.label);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &*label));
        if self.waits(field) {
            spin(ui, text);
        } else {
            let marked = response.hovered() || response.has_focus();
            let ink = if marked { pal().ink } else { pal().muted };
            paint_chevron(ui, area.center() - vec2(4.0, 0.0), ink);
        }
        let mut picked = None;
        Popup::menu(&response)
            .anchor(text)
            .width(text.width())
            .show(|ui| {
                ui.set_min_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .max_height(ui.spacing().combo_height)
                    .show(ui, |ui| {
                        picked = self.options(ui, (id, field), value, options);
                    });
            });
        picked
    }

    /// What an open list has: its options, and why there are none.
    fn options(
        &self,
        ui: &mut Ui,
        (id, field): (&str, &Field),
        value: &str,
        options: &[Choice],
    ) -> Option<String> {
        let mut picked = None;
        ui.spacing_mut().button_padding.x = 9.0;
        let note = if self.waits(field) {
            Some(t!("fields.loading").into_owned())
        } else {
            let none = || options.is_empty().then(|| t!("fields.none").into_owned());
            self.gone(id, field).or_else(none)
        };
        if let Some(note) = note {
            let text = RichText::new(note).size(12.0).color(pal().muted);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(9, 4))
                .show(ui, |ui| ui.add(egui::Label::new(text).wrap()));
        }
        if !value.is_empty() && !options.iter().any(|option| option.value == value) {
            // It closes the list and changes nothing.
            let _ = ui.selectable_label(true, self.labels.get(id, value));
        }
        let refused = |option: &Choice| {
            let mut targets = self.targets.iter();
            matches!(field.input, Input::Target { .. })
                && targets.any(|target| target.id == option.value && target.refused.is_some())
        };
        for option in options {
            let label = egui::Button::selectable(option.value == value, option.shown());
            if ui.add_enabled(!refused(option), label).clicked() {
                picked = Some(option.value.clone());
            }
        }
        picked
    }

    /// A secret can be typed and removed, but one that is kept is never shown.
    fn secret(&self, ui: &mut Ui, id: &str, line: &Line<'_>, edits: &mut Vec<Edit>) {
        let state = self.secrets.get(id).cloned().unwrap_or_default();
        let (name, field) = (line.id, line.field);
        let (mut text, hint, note) = match &state {
            SecretState::Unset => (String::new(), None, None),
            SecretState::Set => {
                let dots = RichText::new(DOTS).color(pal().ink);
                (String::new(), Some(dots), Some(t!("targets.secret.set")))
            }
            SecretState::Typed { text, .. } => (text.clone(), None, None),
            SecretState::Removed => {
                let note = t!("targets.secret.removed");
                let hint = RichText::new(&*note).color(pal().muted);
                (String::new(), Some(hint), Some(note))
            }
        };
        let line = Line {
            hint: hint.unwrap_or_else(|| line.hint.clone()),
            secret: true,
            ..*line
        };
        let response = line.show(ui, &mut text);
        describe(ui, name, field, note.as_deref().unwrap_or_default());
        let mut send = |edit| edits.push(Edit::Secret(id.to_owned(), edit));
        if response.changed() {
            // Nothing typed is no secret: it does not remove the one that is kept.
            send(if text.is_empty() {
                SecretEdit::Keep
            } else {
                SecretEdit::Typed(text)
            });
        } else if text.is_empty()
            && let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), name)
        {
            // Undo would bring back a secret that was saved.
            state.clear_undoer();
            state.store(ui.ctx(), name);
        }
        let (mark, label, edit) = match state {
            SecretState::Set => ("×", t!("targets.secret.clear", field = field.label), {
                SecretEdit::Remove
            }),
            SecretState::Removed | SecretState::Typed { kept: true, .. } => (
                "",
                t!("targets.secret.keep", field = field.label),
                SecretEdit::Keep,
            ),
            _ => {
                if response.lost_focus() {
                    edits.push(Edit::Left(id.to_owned()));
                }
                return;
            }
        };
        let center = pos2(response.rect.right() - 16.0, response.rect.center().y);
        let area = Rect::from_center_size(center, vec2(24.0, 24.0));
        let mut end = ui.new_child(UiBuilder::new().id_salt("end").max_rect(area));
        if glyph(&mut end, mark, &label, false).clicked() {
            send(edit);
        }
        if mark.is_empty() {
            paint_undo(ui, center);
        }
        if response.lost_focus() {
            edits.push(Edit::Left(id.to_owned()));
        }
    }
}

/// A row without room for a label beside the controls: it is above them.
fn stacked(
    ui: &mut Ui,
    label: &str,
    hint: Option<(&str, crate::Color32)>,
    controls: impl FnOnce(&mut Ui),
) {
    let top = ui.cursor().min.y;
    let line = Stroke::new(1.0_f32, pal().soft_line);
    ui.painter().hline(ui.max_rect().x_range(), top, line);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let text = RichText::new(label).size(13.0).color(pal().ink);
            ui.add(egui::Label::new(text).wrap());
            if let Some((hint, color)) = hint {
                let text = RichText::new(hint).size(12.0).color(color);
                ui.add(egui::Label::new(text).wrap());
            }
            ui.add_space(3.0);
            controls(ui);
        });
}

/// Shows that the options of a field are being read, where its chevron is otherwise.
fn spin(ui: &Ui, field: Rect) {
    let center = pos2(field.right() - 18.0, field.center().y);
    let area = Rect::from_center_size(center, vec2(12.0, 12.0));
    egui::Spinner::new().color(pal().muted).paint_at(ui, area);
}

/// An arrow back, which not every font has.
fn paint_undo(ui: &Ui, center: egui::Pos2) {
    let stroke = Stroke::new(1.2_f32, pal().muted);
    let at = |angle: f32| center + 4.5 * egui::Vec2::angled(angle.to_radians());
    let arc: Vec<_> = (0..=12)
        .map(|step| at(200.0 + step as f32 * 22.5))
        .collect();
    let tip = arc[0];
    let painter = ui.painter();
    painter.add(egui::Shape::line(arc, stroke));
    painter.line_segment([tip, tip + vec2(-1.0, -4.0)], stroke);
    painter.line_segment([tip, tip + vec2(3.6, -1.4)], stroke);
}

/// A few options side by side. It is one stop for Tab, and arrows move the choice.
fn choose(
    ui: &mut Ui,
    field: &Field,
    value: &str,
    options: &[Choice],
    widths: &[f32],
) -> Option<String> {
    let size = vec2(frame_width(widths), CONTROL);
    let (frame, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.scope_id().with("choice");
    let group = ui.interact(frame, id, Sense::focusable_noninteractive());
    let chosen = options.iter().position(|option| option.value == value);
    group.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, true, &field.label));
    describe(ui, id, field, "");
    if let Some(chosen) = chosen {
        let shown = options[chosen].shown();
        ui.ctx()
            .accesskit_node_builder(id, |node| node.set_value(shown));
    }
    segment_frame(ui, frame);
    if group.has_focus() || !field.error.is_empty() {
        let color = if field.error.is_empty() {
            pal().accent
        } else {
            pal().error
        };
        let stroke = Stroke::new(1.0_f32, color);
        ui.painter()
            .rect_stroke(frame, 8.0, stroke, egui::StrokeKind::Inside);
    }
    let mut picked = None;
    let mut x = frame.left() + 4.0;
    for (option, width) in options.iter().zip(widths) {
        let rect = pos2(x, frame.top() + 3.0);
        let rect = Rect::from_min_size(rect, vec2(*width, CONTROL - 6.0));
        x += width + 2.0;
        let selected = option.value == value;
        let response = ui.interact(rect, id.with(&option.value), Sense::CLICK);
        response.widget_info(|| {
            WidgetInfo::selected(Role::RadioButton, true, selected, option.shown())
        });
        paint_segment(ui, rect, option.shown(), selected, response.hovered());
        if response.clicked() {
            group.request_focus();
            picked = Some(option.value.clone());
        }
    }
    if group.has_focus() {
        let filter = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
        let next = ui.input(|input| moved(input, chosen, options.len()));
        picked = next.map(|next| options[next].value.clone()).or(picked);
    }
    picked
}

/// The option that a key moves the choice to.
fn moved(input: &egui::InputState, chosen: Option<usize>, count: usize) -> Option<usize> {
    let pressed = |keys: [Key; 2]| keys.iter().any(|key| input.key_pressed(*key));
    if pressed([Key::ArrowRight, Key::ArrowDown]) {
        Some(chosen.map_or(0, |chosen| (chosen + 1) % count))
    } else if pressed([Key::ArrowLeft, Key::ArrowUp]) {
        Some(chosen.map_or(count - 1, |chosen| (chosen + count - 1) % count))
    } else if input.key_pressed(Key::Home) {
        Some(0)
    } else if input.key_pressed(Key::End) {
        Some(count - 1)
    } else if input.key_pressed(Key::Space) && chosen.is_none() {
        Some(0)
    } else {
        None
    }
}

/// Lets the person pick a path in the dialog of the system, starting at the current one.
pub(crate) fn pick(root: &Path, current: &str, pick: Pick) -> Option<String> {
    let current = root.join(current);
    let start = current
        .ancestors()
        .find(|path| path.is_dir())
        .unwrap_or(root);
    let dialog = rfd::FileDialog::new().set_directory(start);
    let path = match pick {
        Pick::File => dialog.pick_file(),
        Pick::Directory => dialog.pick_folder(),
    }?;
    Some(relative(root, &path))
}

/// A path as a field has it: relative to the project with `/` when it is inside, `.` for the
/// project itself, and absolute otherwise. Without a project it stays as it is.
fn relative(root: &Path, path: &Path) -> String {
    if root.as_os_str().is_empty() {
        return path.to_string_lossy().into_owned();
    }
    let real: Option<PathBuf> = dunce::canonicalize(path).ok();
    let inside = path
        .strip_prefix(root)
        .ok()
        .or_else(|| real.as_deref()?.strip_prefix(root).ok());
    let Some(inside) = inside else {
        return path.to_string_lossy().into_owned();
    };
    let parts: Vec<_> = inside
        .components()
        .filter_map(|part| match part {
            Component::Normal(part) => Some(part.to_string_lossy()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests;
