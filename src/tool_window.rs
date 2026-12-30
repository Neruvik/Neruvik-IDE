//! Windows that stay open beside the work, such as the search in the project, and the popups at
//! the caret.
//!
//! They are no dialogs: they do not cover the window, and nothing waits for an answer. For a
//! question use [`crate::dialog`].

use crate::button::IconButton;
use crate::theme::{control, radius, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use crate::{menu, pal};
use egui::{
    Align, Align2, Context, Frame, Id, Layout, Margin, Pos2, Rect, Role, Sense, Stroke, Ui, Vec2,
    WidgetInfo, Window, pos2, vec2,
};

/// The height of the row with the title.
const HEADER: f32 = 44.0;
const FOOTER: f32 = 30.0;
/// Between the edge of a window and its content.
const MARGIN: i8 = 16;
/// Between the last button of the header and the edge.
const BUTTON_EDGE: f32 = 8.0;
/// What stays free beside a window when the app is narrow.
const FREE: f32 = 24.0;
/// Between the caret and what opens below it.
const BELOW_CARET: f32 = 4.0;

#[derive(Clone, Copy)]
enum Size {
    /// As high as its content.
    Width(f32),
    /// The person can change it.
    Resizable(Vec2),
}

#[derive(Clone, Copy)]
enum Place {
    Middle,
    /// So far below the top of the app.
    Top(f32),
    /// Below the caret. It moves with the text and not on its own.
    Caret(Pos2),
}

/// A window with a title and a button that closes it. The person can move it, and it opens again
/// where it was.
#[must_use = "a window is only drawn by `show`"]
pub(crate) struct ToolWindow<'a> {
    id: Id,
    title: String,
    beside: Option<String>,
    size: Size,
    place: Place,
    /// What the pin button is called, and whether it was pressed.
    pin: Option<(String, &'a mut bool)>,
}

impl<'a> ToolWindow<'a> {
    /// As wide as this, and as high as its content.
    pub(crate) fn new(id: &'static str, title: impl Into<String>, width: f32) -> Self {
        Self {
            id: Id::unique(id),
            title: title.into(),
            beside: None,
            size: Size::Width(width),
            place: Place::Middle,
            pin: None,
        }
    }

    /// The person can make it larger and smaller. This is its size at first.
    pub(crate) fn resizable(id: &'static str, title: impl Into<String>, size: Vec2) -> Self {
        Self {
            size: Size::Resizable(size),
            ..Self::new(id, title, size.x)
        }
    }

    /// A muted text after the title, such as a shortcut or a count.
    pub(crate) fn beside(mut self, text: impl Into<String>) -> Self {
        self.beside = Some(text.into());
        self
    }

    /// Opens so far below the top, for one to type in: what is above the middle is seen first.
    pub(crate) fn top(mut self, top: f32) -> Self {
        self.place = Place::Top(top);
        self
    }

    /// Belongs to the place in the text at `caret`.
    pub(crate) fn caret(mut self, caret: Pos2) -> Self {
        self.place = Place::Caret(caret);
        self
    }

    /// It can be a panel too: a button in the header makes it one, and sets `pressed`.
    pub(crate) fn pin(mut self, name: impl Into<String>, pressed: &'a mut bool) -> Self {
        self.pin = Some((name.into(), pressed));
        self
    }

    /// Draws it while it is `open`, which its button changes.
    pub(crate) fn show<R>(
        mut self,
        ctx: &Context,
        open: &mut bool,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> Option<R> {
        if !*open {
            return None;
        }
        let screen = ctx.content_rect();
        let most = (screen.size() - Vec2::splat(2.0 * FREE)).max(vec2(100.0, 100.0));
        let window = window(self.id, &self.title).frame(frame(ctx));
        let window = match self.place {
            Place::Middle => window
                .pivot(Align2::CENTER_CENTER)
                .default_pos(screen.center()),
            Place::Top(top) => window
                .pivot(Align2::CENTER_TOP)
                .default_pos(pos2(screen.center().x, screen.top() + top)),
            Place::Caret(caret) => window.fixed_pos(caret + vec2(0.0, BELOW_CARET)),
        };
        let window = match self.size {
            Size::Width(_) => window.resizable(false),
            Size::Resizable(size) => window.default_size(size.min(most)).max_size(most),
        };
        let shown = window.show(ctx, |ui| {
            describe(ui, &self.title);
            if let Size::Width(width) = self.size {
                ui.set_width(width.min(most.x));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            *open = !self.header(ui);
            Frame::new()
                .inner_margin(Margin::same(MARGIN))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = control::GAP;
                    ui.set_width(ui.available_width());
                    contents(ui)
                })
                .inner
        });
        shown?.inner
    }

    /// True when the window was closed.
    fn header(&mut self, ui: &mut Ui) -> bool {
        let size = vec2(ui.available_width(), HEADER);
        // It takes no clicks, so dragging it moves the window.
        let (rect, title) = ui.allocate_exact_size(size, Sense::hover());
        title.widget_info(|| WidgetInfo::labeled(Role::Label, true, &self.title));
        let middle = rect.center().y;
        let right = rect.right() - BUTTON_EDGE - control::TOOLBAR;
        let place = Rect::from_center_size(
            pos2(right + control::TOOLBAR / 2.0, middle),
            Vec2::splat(control::TOOLBAR),
        );
        let close = IconButton::close(t!("common.close"));
        let close = close.show_at(ui, self.id.with("close"), place);
        let right = if let Some((name, pressed)) = &mut self.pin {
            let right = right - control::GAP - control::TOOLBAR;
            let place = Rect::from_center_size(
                pos2(right + control::TOOLBAR / 2.0, middle),
                Vec2::splat(control::TOOLBAR),
            );
            let button = IconButton::new(MenuIcon::Pin, name.as_str());
            **pressed |= button.show_at(ui, self.id.with("pin"), place).clicked();
            right
        } else {
            right
        };
        let left = rect.left() + f32::from(MARGIN);
        let room = right - control::GAP - left;
        let format = text::weighted(text::HEADING, text::SEMIBOLD, pal().ink);
        let title = parts::text(ui, &self.title, format, room);
        parts::paint_text(ui, &title, left, middle);
        let after = left + title.size().x + 10.0;
        if let Some(beside) = &self.beside {
            let font = egui::FontId::proportional(text::SMALL);
            let format = egui::TextFormat::simple(font, pal().muted);
            let beside = parts::text(ui, beside, format, right - control::GAP - after);
            parts::paint_text(ui, &beside, after, middle + 1.0);
        }
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        close.clicked()
    }
}

/// A line across the window, between two parts of its content.
pub(crate) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let across = rect.x_range().expand(f32::from(MARGIN));
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter().hline(across, rect.center().y, line);
}

/// The last row of a window, with keys or a count. It has no button that cancels: there is
/// nothing to cancel.
pub(crate) fn footer<R>(ui: &mut Ui, row: impl FnOnce(&mut Ui) -> R) -> R {
    rule(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    let size = vec2(ui.available_width(), FOOTER - f32::from(MARGIN));
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), row)
        .inner
}

/// A popup below the caret without a title, such as a list to choose from. The keyboard stays in
/// the editor.
pub(crate) fn at_caret<R>(
    ctx: &Context,
    id: &'static str,
    name: &str,
    caret: Pos2,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let shown = window(Id::unique(id), name)
        .fixed_pos(caret + vec2(0.0, BELOW_CARET))
        .resizable(false)
        .frame(menu::frame(&ctx.global_style()))
        .show(ctx, contents);
    shown?.inner
}

#[expect(clippy::disallowed_methods, reason = "this is the shared window")]
fn window(id: Id, name: &str) -> Window<'static> {
    Window::new(name)
        .id(id)
        .title_bar(false)
        .collapsible(false)
        .constrain(true)
}

fn frame(ctx: &Context) -> Frame {
    Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(radius::WINDOW)
        .shadow(ctx.global_style().visuals.window_shadow)
}

/// Gives the node of the window its name, which a title bar of egui would do.
fn describe(ui: &Ui, title: &str) {
    let kind = Some(egui::UiKind::Window);
    let mut around = ui.stack().iter();
    if let Some(window) = around.find(|ui| ui.kind() == kind) {
        ui.ctx().accesskit_node_builder(window.unique_id, |node| {
            node.set_role(egui::accesskit::Role::Pane);
            node.set_label(title);
        });
    }
}

#[cfg(test)]
mod tests;
