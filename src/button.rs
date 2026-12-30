//! The buttons: one look, font and padding wherever they are.
//!
//! [`ActionButton`] has a text, and [`IconButton`] only an icon. Both have three heights, for forms,
//! toolbars and rows. New interface code uses them instead of an [`egui::Button`] or a painted
//! control of its own; the measures are in [`crate::theme`].

use egui::{
    Color32, FontId, Galley, Id, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind,
    TextWrapMode, Ui, Vec2, Widget, WidgetInfo, WidgetText, vec2,
};
use std::sync::Arc;
use std::time::Duration;

use crate::pal;
use crate::theme::{control, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

/// The diameter of the circle that turns in a busy button.
const SPINNER: f32 = 12.0;
/// Between that circle and the text.
const SPINNER_GAP: f32 = 8.0;
/// How long the circle takes to turn once, in seconds.
const SPINNER_TURN: f64 = 1.2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    Quiet,
    Danger,
    DangerOutlined,
    /// Shows something while it is on.
    Toggle(bool),
}

mod split;
pub(crate) use split::SplitButton;

/// Where a button is, which decides its height, padding and font.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Size {
    /// Dialogs and forms.
    Normal,
    Toolbar,
    /// Rows and cards.
    Row,
}

impl Size {
    const fn height(self) -> f32 {
        match self {
            Self::Normal => control::HEIGHT,
            Self::Toolbar => control::TOOLBAR,
            Self::Row => control::ROW,
        }
    }

    const fn padding(self) -> f32 {
        match self {
            Self::Normal => 14.0,
            Self::Toolbar => 10.0,
            Self::Row => 8.0,
        }
    }

    const fn text(self) -> f32 {
        match self {
            Self::Normal => text::BODY,
            Self::Toolbar | Self::Row => text::SMALL,
        }
    }

    const fn radius(self) -> u8 {
        match self {
            Self::Normal => radius::CONTROL,
            Self::Toolbar | Self::Row => radius::SMALL,
        }
    }

    /// The ring of the focus: around the button, or inside it in a row that is lower than the
    /// button and would cut it off.
    fn ring(self, ui: &Ui, response: &Response) {
        if response.rect.height() < self.height() {
            focus_ring_in(ui, response, response.rect, self.radius());
        } else {
            focus_ring(ui, response, self.radius());
        }
    }
}

/// What the pointer does to a button. The focus is no part of it: the ring shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Touch {
    None,
    Hovered,
    Pressed,
}

impl Touch {
    fn of(response: &Response) -> Self {
        if response.is_pointer_button_down_on() {
            Self::Pressed
        } else if response.hovered() {
            Self::Hovered
        } else {
            Self::None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    fill: Color32,
    /// The outline; [`Color32::TRANSPARENT`] when there is none.
    line: Color32,
    ink: Color32,
}

impl Look {
    /// The look of what lies flat on its background until the pointer is over it.
    fn quiet(touch: Touch) -> Self {
        let p = pal();
        let (fill, ink) = match touch {
            Touch::None => (Color32::TRANSPARENT, p.muted),
            Touch::Hovered => (p.hover, p.ink),
            Touch::Pressed => (p.active, p.active_ink),
        };
        Self {
            fill,
            line: Color32::TRANSPARENT,
            ink,
        }
    }

    fn paint(self, ui: &Ui, rect: Rect, radius: u8) {
        let line = Stroke::new(1.0_f32, self.line);
        ui.painter()
            .rect(rect, radius, self.fill, line, StrokeKind::Inside);
    }
}

impl Kind {
    fn look(self, touch: Touch) -> Look {
        let p = pal();
        let filled = |fill: Color32| Look {
            fill: match touch {
                Touch::None => fill,
                Touch::Hovered => fill.lerp_to_gamma(Color32::WHITE, 0.16),
                Touch::Pressed => fill.lerp_to_gamma(Color32::BLACK, 0.18),
            },
            line: Color32::TRANSPARENT,
            ink: p.on_accent,
        };
        let outlined = |ink| {
            let (fill, line) = match touch {
                Touch::None => (p.card, p.line),
                Touch::Hovered => (p.hover, p.accent_line),
                Touch::Pressed => (p.active, p.accent),
            };
            Look { fill, line, ink }
        };
        match self {
            Self::Primary => filled(p.accent),
            Self::Danger => filled(p.error),
            Self::Secondary => outlined(p.ink),
            Self::DangerOutlined => outlined(p.error),
            Self::Toggle(true) => Look {
                fill: match touch {
                    Touch::Hovered => p.active.lerp_to_gamma(p.ink, 0.06),
                    Touch::None | Touch::Pressed => p.active,
                },
                line: p.accent,
                ink: p.active_ink,
            },
            Self::Toggle(false) => outlined(if touch == Touch::Pressed {
                p.active_ink
            } else {
                p.ink
            }),
            Self::Quiet => Look {
                ink: p.ink,
                ..Look::quiet(touch)
            },
        }
    }
}

/// A button with a label and, if set, an icon before it.
///
/// The label stays on one line. Where a plain `egui` label would wrap, it ends with "…", and the
/// whole text is shown on hover.
#[must_use = "a button is only shown when it is added to a `Ui`"]
pub(crate) struct ActionButton {
    label: String,
    kind: Kind,
    size: Size,
    icon: Option<MenuIcon>,
    enabled: bool,
    busy: bool,
    min_width: f32,
    name: Option<String>,
}

impl ActionButton {
    fn new(kind: Kind, label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind,
            size: Size::Normal,
            icon: None,
            enabled: true,
            busy: false,
            min_width: 0.0,
            name: None,
        }
    }

    /// The main action, at most one in a place.
    pub(crate) fn primary(label: impl Into<String>) -> Self {
        Self::new(Kind::Primary, label)
    }

    /// Any other action, such as Cancel.
    pub(crate) fn secondary(label: impl Into<String>) -> Self {
        Self::new(Kind::Secondary, label)
    }

    /// An action in a bar or a row that has no outline until the pointer is over it.
    pub(crate) fn quiet(label: impl Into<String>) -> Self {
        Self::new(Kind::Quiet, label)
    }

    /// The action that destroys something, in the dialog that confirms it.
    pub(crate) fn danger(label: impl Into<String>) -> Self {
        Self::new(Kind::Danger, label)
    }

    /// Opens the dialog that confirms destroying something.
    pub(crate) fn danger_outlined(label: impl Into<String>) -> Self {
        Self::new(Kind::DangerOutlined, label)
    }

    /// Stays pressed while what it shows is `on`. A second click undoes the first.
    pub(crate) fn toggle(label: impl Into<String>, on: bool) -> Self {
        Self::new(Kind::Toggle(on), label)
    }

    /// The height for a toolbar.
    pub(crate) fn toolbar(mut self) -> Self {
        self.size = Size::Toolbar;
        self
    }

    /// The height for a row or a card.
    pub(crate) fn row(mut self) -> Self {
        self.size = Size::Row;
        self
    }

    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What it started is still running: a circle turns in the place of the icon, and it cannot be
    /// pressed. It keeps the focus. Its label should say what happens, such as "Saving…".
    pub(crate) fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// Makes it wider than its text, such as the only button of a narrow panel.
    pub(crate) fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// What a screen reader says in place of the label, where that alone does not tell this button
    /// from another one.
    pub(crate) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Shows the button, and a menu below it while it is open.
    pub(crate) fn menu(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui)) -> Response {
        let response = ui.add(self);
        crate::menu::below(&response).show(contents);
        response
    }

    /// Shows the button, and below it a small form while it is open. Unlike a menu it stays when
    /// something in it is clicked; the contents close it with `ui.close()`.
    pub(crate) fn form(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui)) -> Response {
        let response = ui.add(self);
        egui::Popup::from_toggle_button_response(&response)
            .gap(crate::theme::menu::GAP)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(contents);
        response
    }

    /// How wide it is with its whole text, to lay out several of them.
    pub(crate) fn width(&self, ui: &Ui) -> f32 {
        let font = FontId::proportional(self.size.text());
        let galley = ui
            .painter()
            .layout_no_wrap(self.label.clone(), font, Color32::PLACEHOLDER);
        (galley.size().x + self.around()).max(self.min_width)
    }

    /// The room at the sides of the text, with the icon.
    fn around(&self) -> f32 {
        let (lead, closer) = self.lead();
        2.0 * self.size.padding() - closer + lead
    }

    /// The room before the text beside the padding, and what the padding there is reduced by.
    fn lead(&self) -> (f32, f32) {
        if self.busy {
            (SPINNER + SPINNER_GAP, 0.0)
        } else if self.icon.is_some() {
            (control::ICON + control::ICON_GAP, 2.0)
        } else {
            (0.0, 0.0)
        }
    }

    /// Draws it in `rect` of a bar that is laid out by hand; [`ActionButton::width`] says how wide
    /// that has to be. In a narrower one the text ends with "…".
    pub(crate) fn show_at(self, ui: &mut Ui, id: Id, rect: Rect) -> Response {
        if !self.enabled && ui.is_enabled() {
            let place = |ui: &mut Ui| self.enabled(true).show_at(ui, id, rect);
            return ui.add_enabled(false, place);
        }
        let room = (rect.width() - self.around()).max(0.0);
        let galley = self.galley(ui, TextWrapMode::Truncate, room);
        let response = ui.interact(rect, id, self.sense());
        self.dress(ui, response, galley)
    }

    fn galley(&self, ui: &Ui, wrap: TextWrapMode, room: f32) -> Arc<Galley> {
        let font = FontId::proportional(self.size.text());
        WidgetText::from(self.label.as_str()).into_galley(ui, Some(wrap), room, font)
    }

    fn sense(&self) -> Sense {
        if self.busy {
            Sense::focusable_noninteractive()
        } else {
            Sense::click()
        }
    }

    fn draw(&self, ui: &mut Ui) -> Response {
        let around = self.around();
        let wrap = match ui.wrap_mode() {
            TextWrapMode::Extend => TextWrapMode::Extend,
            TextWrapMode::Wrap | TextWrapMode::Truncate => TextWrapMode::Truncate,
        };
        // In rows that wrap, a button without room goes to the next row before its text is cut.
        let width = if ui.layout().is_horizontal() && ui.layout().main_wrap() {
            ui.max_rect().width()
        } else {
            ui.available_width()
        };
        let room = (width - around).max(0.0);
        let galley = self.galley(ui, wrap, room);
        let width = (galley.size().x + around).max(self.min_width);
        let size = vec2(width, self.size.height());
        let (_, response) = ui.allocate_at_least(size, self.sense());
        self.dress(ui, response, galley)
    }

    /// Everything but the place: the role, the look, and the whole text of a cut one.
    fn dress(&self, ui: &Ui, response: Response, galley: Arc<Galley>) -> Response {
        let (lead, closer) = self.lead();
        let rect = response.rect;
        let enabled = ui.is_enabled() && !self.busy;
        let name = self.name.as_ref().unwrap_or(&self.label);
        response.widget_info(|| match self.kind {
            Kind::Toggle(on) => WidgetInfo::selected(Role::Button, enabled, on, name),
            _ => WidgetInfo::labeled(Role::Button, enabled, name),
        });
        if self.busy {
            ui.ctx()
                .accesskit_node_builder(response.id, egui::accesskit::Node::set_busy);
        }
        if ui.is_rect_visible(rect) {
            let look = self.kind.look(Touch::of(&response));
            look.paint(ui, rect, self.size.radius());
            // What is wider than its content has it in the middle.
            let content = Rect::from_center_size(
                rect.center() - vec2(closer / 2.0, 0.0),
                vec2(lead + galley.size().x, rect.height()),
            );
            if self.busy {
                let center = content.left_center() + vec2(SPINNER / 2.0, 0.0);
                paint_spinner(ui, center, look.ink);
            } else if let Some(icon) = self.icon {
                let center = content.left_center() + vec2(control::ICON / 2.0, 0.0);
                let square = Rect::from_center_size(center, Vec2::splat(control::ICON));
                menu_icons::paint(ui, square, icon, look.ink);
            }
            let at = content.right_center() - vec2(galley.size().x, galley.size().y / 2.0);
            let elided = galley.elided;
            ui.painter().galley(at, galley, look.ink);
            self.size.ring(ui, &response);
            if elided {
                return response.on_hover_text(&self.label);
            }
        }
        response
    }
}

impl Widget for ActionButton {
    fn ui(self, ui: &mut Ui) -> Response {
        // What is disabled as a whole already has the paler colors. A child `Ui` would not go to
        // the next row where there is no room.
        if !self.enabled && ui.is_enabled() {
            return ui.add_enabled(false, self.enabled(true));
        }
        self.draw(ui)
    }
}

/// A square button with an icon, for toolbars and rows. Its name is the tooltip and what a screen
/// reader says.
#[must_use = "a button is only shown when it is added to a `Ui`"]
pub(crate) struct IconButton {
    icon: MenuIcon,
    name: String,
    size: Size,
    /// How it stands out, when it is more than an icon in a bar.
    kind: Option<Kind>,
    tint: Option<Color32>,
    selected: Option<bool>,
    enabled: bool,
    hint: Option<String>,
    shortcut: Option<egui::KeyboardShortcut>,
}

impl IconButton {
    /// A button for a toolbar, and for whatever has no height of its own.
    pub(crate) fn new(icon: MenuIcon, name: impl Into<String>) -> Self {
        Self {
            icon,
            name: name.into(),
            size: Size::Toolbar,
            kind: None,
            tint: None,
            selected: None,
            enabled: true,
            hint: None,
            shortcut: None,
        }
    }

    /// Closes, removes or clears something: always the same icon.
    pub(crate) fn close(name: impl Into<String>) -> Self {
        Self::new(MenuIcon::X, name)
    }

    /// Starts something.
    pub(crate) fn run(name: impl Into<String>) -> Self {
        Self::new(MenuIcon::Play, name).tint(pal().green)
    }

    /// Stops what runs.
    pub(crate) fn stop(name: impl Into<String>) -> Self {
        Self::new(MenuIcon::Stop, name).tint(pal().error)
    }

    /// The main action of a place that has no room for a text, which is only to send to the agent.
    pub(crate) fn primary(mut self) -> Self {
        self.kind = Some(Kind::Primary);
        self
    }

    /// With an outline, such as what takes the place of the main action while that runs.
    pub(crate) fn outlined(mut self) -> Self {
        self.kind = Some(Kind::Secondary);
        self
    }

    /// The height of a form, beside fields and buttons with the normal height.
    pub(crate) fn normal(mut self) -> Self {
        self.size = Size::Normal;
        self
    }

    /// The height for a row or a card.
    pub(crate) fn row(mut self) -> Self {
        self.size = Size::Row;
        self
    }

    /// A color with a meaning, such as green for running.
    pub(crate) fn tint(mut self, tint: Color32) -> Self {
        self.tint = Some(tint);
        self
    }

    /// A longer tooltip than the name, which a screen reader still says.
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The keys that do the same, for the tooltip.
    pub(crate) fn shortcut(mut self, shortcut: egui::KeyboardShortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    /// Makes it a switch between two states, which a screen reader says too.
    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Draws it in `rect` of a row that is laid out by hand.
    pub(crate) fn show_at(self, ui: &mut Ui, id: Id, rect: Rect) -> Response {
        if !self.enabled && ui.is_enabled() {
            let place = |ui: &mut Ui| self.enabled(true).show_at(ui, id, rect);
            return ui.add_enabled(false, place);
        }
        let response = ui.interact(rect, id, Sense::click());
        self.dress(ui, response)
    }

    /// Like [`Self::show_at`], but Tab passes it by: the keyboard has another way to do the same.
    pub(crate) fn show_aside(self, ui: &Ui, id: Id, rect: Rect) -> Response {
        let response = ui.interact(rect, id, Sense::CLICK);
        self.dress(ui, response)
    }

    /// Everything but the place: the role, the look and the tooltip.
    fn dress(self, ui: &Ui, response: Response) -> Response {
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.selected {
            Some(selected) => WidgetInfo::selected(Role::Button, enabled, selected, &self.name),
            None => WidgetInfo::labeled(Role::Button, enabled, &self.name),
        });
        if ui.is_rect_visible(response.rect) {
            let touch = Touch::of(&response);
            let quiet = || Look::quiet(touch);
            let mut look = self.kind.map_or_else(quiet, |kind| kind.look(touch));
            if self.selected == Some(true) {
                look = Look {
                    line: pal().accent_line,
                    ..Look::quiet(Touch::Pressed)
                };
            }
            look.paint(ui, response.rect, self.size.radius());
            let square = Rect::from_center_size(response.rect.center(), Vec2::splat(control::ICON));
            menu_icons::paint(ui, square, self.icon, self.tint.unwrap_or(look.ink));
            self.size.ring(ui, &response);
        }
        let hint = self.hint.as_ref().unwrap_or(&self.name);
        crate::tooltip::tooltip(response, hint, self.shortcut)
    }
}

impl Widget for IconButton {
    fn ui(self, ui: &mut Ui) -> Response {
        if !self.enabled && ui.is_enabled() {
            return ui.add_enabled(false, self.enabled(true));
        }
        let size = Vec2::splat(self.size.height());
        let (_, response) = ui.allocate_exact_size(size, Sense::click());
        self.dress(ui, response)
    }
}

/// The ring around a control with the keyboard focus: Enter presses it, so it has to stand out.
pub(crate) fn focus_ring(ui: &Ui, response: &Response, radius: u8) {
    if response.has_focus() {
        let out = control::RING_GAP + control::RING;
        ui.painter().rect_stroke(
            response.rect.expand(out),
            f32::from(radius) + out,
            Stroke::new(control::RING, pal().accent),
            StrokeKind::Inside,
        );
    }
}

/// The same ring on the edge of `rect`, for a control that has no room around it.
pub(crate) fn focus_ring_in(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        let stroke = Stroke::new(control::RING, pal().accent);
        ui.painter()
            .rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    }
}

pub(crate) fn paint_spinner(ui: &Ui, center: egui::Pos2, ink: Color32) {
    let track = Stroke::new(1.6_f32, ink.gamma_multiply(0.35));
    let radius = (SPINNER - track.width) / 2.0;
    #[expect(clippy::cast_possible_truncation, reason = "a part of one turn")]
    let turn = (ui.input(|input| input.time) / SPINNER_TURN).fract() as f32;
    // It starts at the top.
    let angle = (turn - 0.25) * std::f32::consts::TAU;
    ui.painter().circle_stroke(center, radius, track);
    let dot = center + radius * Vec2::angled(angle);
    ui.painter().add(Shape::circle_filled(dot, 1.5, ink));
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

#[cfg(test)]
mod tests;
