//! The menus of the title bar and the results of the search: a window with captions and rows that
//! can have an icon, a note, a second line and buttons.

use super::menu_icons::MenuIcon;
use super::parts::{self, Part};
use crate::button::IconButton;
use crate::theme::{self, control, radius, row};
use crate::{pal, theme::text};
use egui::{
    Color32, Frame, Id, Margin, Popup, PopupCloseBehavior, Rect, RectAlign, Response, Role, Sense,
    Shadow, Stroke, Ui, WidgetInfo, pos2, vec2,
};

/// The room between the window and its rows.
const INSET: i8 = 6;
/// The room at the sides of a row.
const SIDE: f32 = 10.0;
/// The square of the tile with the first letter of a project.
pub(super) const TILE: f32 = 28.0;

pub(super) fn frame(line: Color32) -> Frame {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0_f32, line))
        .corner_radius(radius::WINDOW)
        .inner_margin(Margin::same(INSET))
        .shadow(Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(if pal().is_light() { 60 } else { 110 }),
        })
}

/// Under which end of the control the menu begins.
#[derive(Clone, Copy)]
pub(super) enum Side {
    Left,
    Right,
}

/// The menu of a control of the title bar, while it is open. `anchor` reaches to the bottom of the
/// bar.
pub(super) fn popup<R>(
    response: &Response,
    (anchor, side): (Rect, Side),
    width: f32,
    close: PopupCloseBehavior,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let align = match side {
        Side::Left => RectAlign::BOTTOM_START,
        Side::Right => RectAlign::BOTTOM_END,
    };
    let shown = Popup::from_toggle_button_response(response)
        .anchor(anchor)
        .align(align)
        .align_alternatives(&[])
        .gap(4.0)
        .width(width)
        .frame(frame(pal().line))
        .close_behavior(close)
        .show(|ui| {
            ui.set_width(width - 2.0 * f32::from(INSET));
            ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
            contents(ui)
        });
    shown.map(|shown| shown.inner)
}

pub(super) fn is_open(response: &Response) -> bool {
    Popup::is_id_open(&response.ctx, Popup::default_response_id(response))
}

pub(super) fn caption(ui: &mut Ui, title: &str) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), row::DENSE), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, title));
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().muted);
    let title = parts::text(ui, title, format, rect.width() - 2.0 * SIDE);
    parts::paint_text(ui, &title, rect.left() + SIDE, rect.center().y);
}

pub(super) fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
    let line = Stroke::new(1.0_f32, pal().soft_line);
    ui.painter().hline(
        rect.shrink2(vec2(4.0, 0.0)).x_range(),
        rect.center().y,
        line,
    );
}

/// How the text at the end of a row looks.
#[derive(Clone, Copy)]
enum End {
    Muted,
    /// It leads somewhere.
    Link,
    /// A command, in the font of code.
    Command,
    /// A key in a small box.
    Key,
}

/// What was pressed in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pressed {
    Row,
    /// The button with this place among those of the row.
    Button(usize),
}

/// A row of a menu. The builder methods add what it shows.
#[must_use = "a row is only shown with `show`"]
pub(super) struct Row<'a> {
    title: &'a str,
    lead: Option<Part>,
    strong: bool,
    note: Option<&'a str>,
    below: Option<&'a str>,
    end: Option<(&'a str, End)>,
    name: Option<String>,
    id: Option<Id>,
    buttons: Vec<IconButton>,
    selected: bool,
    height: f32,
}

impl<'a> Row<'a> {
    pub(super) fn new(title: &'a str) -> Self {
        Self {
            title,
            lead: None,
            strong: false,
            note: None,
            below: None,
            end: None,
            name: None,
            id: None,
            buttons: Vec::new(),
            selected: false,
            height: row::NORMAL,
        }
    }

    pub(super) fn icon(self, icon: MenuIcon) -> Self {
        self.lead(Part::Icon(icon, pal().muted))
    }

    pub(super) fn lead(mut self, lead: Part) -> Self {
        self.lead = Some(lead);
        self
    }

    /// The title is a name.
    pub(super) fn strong(mut self) -> Self {
        self.strong = true;
        self
    }

    /// A muted text after the title.
    pub(super) fn note(mut self, note: &'a str) -> Self {
        self.note = Some(note);
        self
    }

    /// A second line, which makes the row higher.
    pub(super) fn below(mut self, below: &'a str) -> Self {
        self.below = Some(below);
        self.height = row::TALL;
        self
    }

    /// A text at the right end, such as a shortcut.
    pub(super) fn end(mut self, end: &'a str) -> Self {
        self.end = Some((end, End::Muted));
        self
    }

    /// The text at the right end leads somewhere.
    pub(super) fn link(mut self, end: &'a str) -> Self {
        self.end = Some((end, End::Link));
        self
    }

    /// The text at the right end is a command.
    pub(super) fn command(mut self, end: &'a str) -> Self {
        self.end = Some((end, End::Command));
        self
    }

    /// The key that chooses the row, at the right end.
    pub(super) fn key(mut self, key: &'a str) -> Self {
        self.end = Some((key, End::Key));
        self
    }

    /// What a screen reader says in place of the title.
    pub(super) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// A button at the right end, after those that are there.
    /// What the row is about, for a list that can change while it is open. Without it the row and
    /// its buttons are known by their place, and a click could go to the row that moves there.
    pub(super) fn about(mut self, what: impl std::hash::Hash + std::fmt::Debug) -> Self {
        self.id = Some(Id::unique(("menu-row", what)));
        self
    }

    pub(super) fn button(mut self, button: IconButton) -> Self {
        self.buttons.push(button.row());
        self
    }

    pub(super) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Paints the text at the end, at most as wide as leaves room for the title. Returns where it
    /// begins.
    fn paint_end(&self, ui: &Ui, left: f32, right: f32, y: f32) -> f32 {
        let Some((end, kind)) = self.end else {
            return right;
        };
        let (font, color) = match kind {
            End::Key => {
                paint_key(ui, end, right, y);
                return right - key_width(ui, end) - 10.0;
            }
            End::Muted => (egui::FontId::proportional(text::SMALL), pal().muted),
            End::Link => (egui::FontId::proportional(text::SMALL), pal().accent),
            End::Command => (egui::FontId::monospace(text::SMALL), pal().muted),
        };
        let format = egui::TextFormat::simple(font, color);
        let end = parts::text(ui, end, format, (right - left) * 0.6);
        let start = right - end.size().x;
        parts::paint_text(ui, &end, start, y);
        start - 10.0
    }

    pub(super) fn show(self, ui: &mut Ui) -> (Response, Option<Pressed>) {
        let size = vec2(ui.available_width(), self.height);
        let (rect, response) = match self.id {
            Some(id) => {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                (rect, ui.interact(rect, id, Sense::click()))
            }
            None => ui.allocate_exact_size(size, Sense::click()),
        };
        let name = self.name.as_deref().unwrap_or(self.title);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
        let fill = if self.selected {
            pal().active
        } else if response.contains_pointer() && ui.is_enabled() {
            pal().hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, radius::SMALL, fill);
        parts::inner_ring(ui, &response, radius::SMALL);
        let y = rect.center().y;
        let mut left = rect.left() + SIDE;
        if let Some(lead) = &self.lead {
            // Whatever is smaller than an icon lies in the middle of its square.
            let square = lead.width().max(control::ICON);
            lead.paint(ui, left + (square - lead.width()) / 2.0, y);
            left += square + 10.0;
        } else {
            // The titles of all rows begin in one line.
            left += control::ICON + 10.0;
        }
        // Buttons are the last.
        let buttons = self.buttons.len() as f32 * (control::ROW + 8.0);
        let right = self.paint_end(ui, left, rect.right() - SIDE - buttons, y);
        let ink = if self.selected {
            pal().active_ink
        } else {
            pal().ink
        };
        let format = if self.strong {
            text::weighted(text::BODY, text::MEDIUM, ink)
        } else {
            egui::TextFormat::simple(egui::FontId::proportional(text::BODY), ink)
        };
        let title = parts::text(ui, self.title, format, right - left);
        let title_y = if self.below.is_some() { y - 8.0 } else { y };
        parts::paint_text(ui, &title, left, title_y);
        let muted = |size| egui::TextFormat::simple(egui::FontId::proportional(size), pal().muted);
        if let Some(note) = self.note {
            let start = left + title.size().x + 10.0;
            if start + 20.0 < right {
                let note = parts::text(ui, note, muted(text::SMALL), right - start);
                parts::paint_text(ui, &note, start, title_y);
            }
        }
        if let Some(below) = self.below {
            let below = parts::text(ui, below, muted(text::CAPTION), right - left);
            parts::paint_text(ui, &below, left, y + 8.0);
        }
        let mut pressed = response.clicked().then_some(Pressed::Row);
        let mut end = rect.right() - SIDE + 4.0;
        for (at, button) in self.buttons.into_iter().enumerate().rev() {
            let place = Rect::from_center_size(
                pos2(end - control::ROW / 2.0, y),
                vec2(control::ROW, control::ROW),
            );
            if button.show_at(ui, response.id.with(at), place).clicked() {
                pressed = Some(Pressed::Button(at));
            }
            end -= control::ROW + 8.0;
        }
        (response, pressed)
    }
}

/// The text of a field in a menu, without a frame, in the middle of `rect`.
#[expect(
    clippy::disallowed_methods,
    reason = "the menu draws the frame of its fields"
)]
pub(super) fn edit(ui: &mut Ui, rect: Rect, query: &mut String, hint: &str) -> Response {
    // A field as high as its line has the text where the painted ones beside it are.
    let line = parts::plain(ui, "x", text::BODY, pal().ink).size().y;
    ui.put(
        Rect::from_center_size(rect.center(), vec2(rect.width(), line)),
        egui::TextEdit::singleline(query)
            .hint_text(hint)
            .font(egui::FontId::proportional(text::BODY))
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .min_size(vec2(0.0, line))
            .desired_width(rect.width()),
    )
}

/// A field that filters the rows below it.
pub(super) fn filter(ui: &mut Ui, query: &mut String, hint: &str) -> Response {
    let (row, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), row::NORMAL + 4.0),
        Sense::hover(),
    );
    let rect = Rect::from_center_size(row.center(), vec2(row.width() - 12.0, control::TOOLBAR));
    let background = ui.painter().add(egui::Shape::Noop);
    let icon = Part::Icon(MenuIcon::Search, pal().muted);
    icon.paint(ui, rect.left() + 8.0, rect.center().y);
    let inner = Rect::from_min_max(
        pos2(rect.left() + 32.0, rect.top()),
        pos2(rect.right() - 8.0, rect.bottom()),
    );
    let response = edit(ui, inner, query, hint);
    let line = if response.has_focus() {
        pal().accent
    } else if response.hovered() {
        pal().accent_line
    } else {
        pal().line
    };
    let shape = egui::epaint::RectShape::new(
        rect,
        radius::CONTROL,
        pal().base,
        Stroke::new(1.0_f32, line),
        egui::StrokeKind::Inside,
    );
    ui.painter().set(background, shape);
    response
}

/// A shortcut as the settings write it: `Ctrl Shift S`, or `⇧⌘S` on macOS.
pub(super) fn keys(ui: &Ui, shortcut: egui::KeyboardShortcut) -> String {
    ui.ctx().format_shortcut(&shortcut).replace('+', " ")
}

/// A key in a small box, such as the shortcut of the search.
pub(super) fn key_width(ui: &Ui, key: &str) -> f32 {
    parts::plain(ui, key, text::CAPTION, pal().muted).size().x + 10.0
}

/// Paints the key so that it ends at `right`.
pub(super) fn paint_key(ui: &Ui, key: &str, right: f32, y: f32) {
    let label = parts::plain(ui, key, text::CAPTION, pal().muted);
    let rect = Rect::from_min_max(
        pos2(right - label.size().x - 10.0, y - 9.0),
        pos2(right, y + 9.0),
    );
    ui.painter().rect(
        rect,
        theme::radius::CHECKBOX,
        pal().card,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    parts::paint_text(ui, &label, rect.left() + 5.0, y);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn a_click_stays_with_its_row_when_one_above_goes_away() {
        let page = |ui: &mut Ui, (rows, pressed): &mut (Vec<&str>, Vec<String>)| {
            for title in rows.iter() {
                let run = IconButton::run(format!("Run {title}"));
                let (_, press) = Row::new(title).about(title).button(run).show(ui);
                if press == Some(Pressed::Button(0)) {
                    pressed.push((*title).to_owned());
                }
            }
        };
        let rows = vec!["Going", "Tests", "Cargo"];
        let mut harness = Harness::new_ui_state(page, (rows, Vec::new()));
        harness.run_steps(3);
        let pos = harness.get_by_label("Run Tests").rect().center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        harness.input_mut().events.push(button(true));
        harness.step();
        // What ran ends in the frame in which the button is let go.
        harness.state_mut().0.remove(0);
        harness.input_mut().events.push(button(false));
        harness.step();
        assert_eq!(harness.state().1, ["Tests"]);
    }
}
