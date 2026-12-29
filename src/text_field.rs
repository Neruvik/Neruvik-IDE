//! A field for text: one line, several lines, or a search.

use egui::epaint::RectShape;
use egui::{
    Align2, FontId, Frame, Id, Margin, Rect, Response, RichText, Shape, Stroke, StrokeKind,
    TextEdit, Ui, Vec2, Widget, pos2, vec2,
};

use crate::button::{IconButton, focus_ring_in};
use crate::pal;
use crate::theme::{control, field, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

#[must_use = "a field is only drawn when it is added to a `Ui`"]
pub(crate) struct TextField<'a> {
    text: &'a mut String,
    /// How many lines are seen at least, in a field with several.
    rows: Option<usize>,
    icon: Option<MenuIcon>,
    hint: String,
    name: Option<String>,
    id: Option<Id>,
    width: f32,
    height: f32,
    /// The room at the right for something else.
    end: f32,
    code: bool,
    secret: bool,
    invalid: bool,
}

impl<'a> TextField<'a> {
    pub(crate) fn new(text: &'a mut String) -> Self {
        Self {
            text,
            rows: None,
            icon: None,
            hint: String::new(),
            name: None,
            id: None,
            width: f32::INFINITY,
            height: control::HEIGHT,
            end: 0.0,
            code: false,
            secret: false,
            invalid: false,
        }
    }

    /// It searches or filters something. With a text it has the button "Clear".
    pub(crate) fn search(text: &'a mut String) -> Self {
        Self::new(text).icon(MenuIcon::Search)
    }

    /// Several lines: at least this many are seen.
    pub(crate) fn rows(mut self, rows: usize) -> Self {
        self.rows = Some(rows);
        self
    }

    /// Shown while the field is empty.
    pub(crate) fn hint(mut self, hint: impl AsRef<str>) -> Self {
        hint.as_ref().clone_into(&mut self.hint);
        self
    }

    /// What a screen reader says, for a field whose label does not belong to it.
    pub(crate) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// The width with the edges. Without it the field takes all there is.
    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// The height of toolbars.
    pub(crate) fn toolbar(mut self) -> Self {
        self.height = control::TOOLBAR;
        self
    }

    /// Leaves room at the right for something that the caller draws there.
    pub(crate) fn end(mut self, room: f32) -> Self {
        self.end = room;
        self
    }

    /// Code, such as a path or a pattern.
    pub(crate) fn code(mut self) -> Self {
        self.code = true;
        self
    }

    /// Hides what is typed.
    pub(crate) fn secret(mut self, secret: bool) -> Self {
        self.secret = secret;
        self
    }

    /// The text is not accepted. Say why below it with [`problem`].
    pub(crate) fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    fn font(&self) -> FontId {
        if self.code {
            FontId::monospace(text::CODE)
        } else {
            FontId::proportional(text::BODY)
        }
    }
}

impl Widget for TextField<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let font = self.font();
        let id = self.id.unwrap_or_else(|| {
            let id = ui.next_auto_id();
            ui.skip_ahead_auto_ids(1);
            id
        });
        let search = self.icon == Some(MenuIcon::Search);
        let clear = search && !self.text.is_empty();
        // The hint of a search says what it is for, also when it has a text.
        let name = self.name.or_else(|| search.then(|| self.hint.clone()));
        let left = if self.icon.is_some() {
            field::TEXT_AFTER_ICON
        } else {
            field::PADDING
        };
        let right = if clear { field::CLEAR } else { field::PADDING };
        let line = ui.fonts_mut(|fonts| fonts.row_height(&font));
        let space = ((self.height - line) / 2.0).max(0.0).floor();
        let margin = Margin {
            left: whole(left),
            right: whole(right.max(self.end)),
            top: whole(space),
            bottom: whole(space),
        };
        #[expect(clippy::disallowed_methods, reason = "this is the shared field")]
        let edit = if let Some(rows) = self.rows {
            TextEdit::multiline(self.text).desired_rows(rows)
        } else {
            TextEdit::singleline(self.text)
                .password(self.secret)
                .align(Align2::LEFT_CENTER)
        };
        let edit = edit
            .id(id)
            .font(font)
            .frame(Frame::NONE.inner_margin(margin))
            .hint_text(RichText::new(self.hint))
            .min_size(vec2(0.0, self.height))
            .desired_width(self.width);
        let below = ui.painter().add(Shape::Noop);
        let mut response = ui.add(edit);
        let rect = response.rect;
        let stroke = if self.invalid {
            pal().error
        } else if response.hovered() {
            pal().accent_line
        } else {
            pal().line
        };
        let stroke = Stroke::new(1.0_f32, stroke);
        let shape = RectShape::new(
            rect,
            radius::CONTROL,
            pal().card,
            stroke,
            StrokeKind::Inside,
        );
        ui.painter().set(below, shape);
        // The ring is on the edge, since a field often has others right beside it.
        focus_ring_in(ui, &response, rect.expand(1.0), radius::CONTROL + 1);
        if let Some(icon) = self.icon {
            let at = pos2(rect.left() + field::ICON, rect.center().y);
            let place = Rect::from_center_size(at, Vec2::splat(control::ICON));
            menu_icons::paint(ui, place, icon, pal().muted);
        }
        if clear {
            let at = pos2(rect.right() - field::ICON, rect.center().y);
            let place = Rect::from_center_size(at, Vec2::splat(control::ROW));
            let button = IconButton::close(t!("common.clear")).row();
            if button.show_aside(ui, id.with("clear"), place).clicked() {
                self.text.clear();
                response.mark_changed();
                response.request_focus();
            }
        }
        if self.invalid || name.is_some() {
            ui.ctx().accesskit_node_builder(id, |node| {
                if self.invalid {
                    node.set_invalid(egui::accesskit::Invalid::True);
                }
                if let Some(name) = name {
                    node.set_label(name);
                }
            });
        }
        response
    }
}

/// Says below a field why its text is not accepted. A screen reader says it with the field.
pub(crate) fn problem(ui: &mut Ui, field: &Response, message: &str) {
    ui.ctx()
        .accesskit_node_builder(field.id, |node| node.set_description(message));
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = field::PROBLEM_GAP;
        let size = Vec2::splat(control::ICON);
        let (place, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        menu_icons::paint(ui, place, MenuIcon::CircleX, pal().error);
        let message = RichText::new(message).size(text::SMALL).color(pal().error);
        ui.add(egui::Label::new(message).wrap());
    });
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the edges of a field are far below 127"
)]
fn whole(space: f32) -> i8 {
    space.round() as i8
}

#[cfg(test)]
mod tests;
