//! Says in a panel, a dialog or a page what happened, what went wrong or what to know, with at
//! most one action beside it.

use egui::accesskit::{Live, Role as Kind};
use egui::{
    Align, Color32, Frame, Label, Layout, Margin, Rect, Response, RichText, ScrollArea, Sense,
    Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::button::ActionButton;
use crate::pal;
use crate::theme::{control, message, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

/// What a message or a notice is about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Info,
    Success,
    Warning,
    Error,
}

impl Tone {
    pub(crate) fn look(self) -> (Color32, MenuIcon) {
        match self {
            Self::Info => (pal().accent, MenuIcon::CircleInfo),
            Self::Success => (pal().green, MenuIcon::CircleCheck),
            Self::Warning => (pal().amber, MenuIcon::Warning),
            Self::Error => (pal().error, MenuIcon::CircleX),
        }
    }

    /// The role, and whether a screen reader says the message when it shows up. An error
    /// interrupts what it says.
    pub(crate) fn spoken(self) -> (Kind, Live) {
        match self {
            Self::Info => (Kind::Note, Live::Off),
            Self::Success | Self::Warning => (Kind::Status, Live::Polite),
            Self::Error => (Kind::Alert, Live::Assertive),
        }
    }
}

#[must_use = "a message is only drawn by `show`"]
pub(crate) struct Message {
    tone: Tone,
    title: Option<String>,
    text: String,
    action: Option<ActionButton>,
    code: bool,
    highest: Option<f32>,
}

impl Message {
    fn new(tone: Tone, text: impl Into<String>) -> Self {
        Self {
            tone,
            title: None,
            text: text.into(),
            action: None,
            code: false,
            highest: None,
        }
    }

    /// Something to know. A screen reader does not say it on its own.
    pub(crate) fn info(text: impl Into<String>) -> Self {
        Self::new(Tone::Info, text)
    }

    pub(crate) fn success(text: impl Into<String>) -> Self {
        Self::new(Tone::Success, text)
    }

    /// Something needs attention before the work goes on.
    pub(crate) fn warning(text: impl Into<String>) -> Self {
        Self::new(Tone::Warning, text)
    }

    /// Something did not work.
    pub(crate) fn error(text: impl Into<String>) -> Self {
        Self::new(Tone::Error, text)
    }

    /// What it is about in a few words. The text explains it then.
    pub(crate) fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The text is what a program wrote.
    pub(crate) fn code(mut self) -> Self {
        self.code = true;
        self
    }

    /// A text that is higher than this scrolls.
    pub(crate) fn highest(mut self, height: f32) -> Self {
        self.highest = Some(height);
        self
    }

    /// What a person can do about it. It is below the text where there is no room beside it.
    pub(crate) fn action(mut self, button: ActionButton) -> Self {
        self.action = Some(button.toolbar());
        self
    }

    /// Draws it, and says whether its action was pressed.
    pub(crate) fn show(self, ui: &mut Ui) -> bool {
        self.draw(ui).is_some_and(|button| button.clicked())
    }

    /// Like [`Self::show`], with the button of the action, for its tooltip.
    pub(crate) fn draw(self, ui: &mut Ui) -> Option<Response> {
        self.show_with(ui, |_| ()).1
    }

    /// Like [`Self::show`], with more below the text: lines of code, or several actions.
    pub(crate) fn show_with<R>(
        mut self,
        ui: &mut Ui,
        more: impl FnOnce(&mut Ui) -> R,
    ) -> (R, Option<Response>) {
        let (color, icon) = self.tone.look();
        let builder = UiBuilder::new().accessibility_role(self.tone.spoken().0);
        let action = self.action.take();
        let room = ui.available_width() - message::TEXT - message::PADDING;
        let beside = action
            .as_ref()
            .map(|button| button.width(ui).ceil())
            .filter(|width| room - width - message::PADDING >= message::LEAST_TEXT);
        let room = room - beside.map_or(0.0, |width| width + message::PADDING);
        ui.scope_builder(builder, |ui| {
            let shown = Frame::new()
                .fill(pal().card)
                .stroke(Stroke::new(1.0_f32, pal().line))
                .corner_radius(radius::CONTROL)
                .inner_margin(Margin {
                    // The line around it takes a point of its own.
                    left: message::EDGE - 1,
                    right: message::EDGE - 1,
                    top: message::ABOVE - 1,
                    bottom: message::ABOVE - 1,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                        ui.spacing_mut().item_spacing.x = message::ICON_GAP;
                        let size = vec2(control::ICON, message::LINE);
                        let (at, _) = ui.allocate_exact_size(size, Sense::hover());
                        let at = Rect::from_center_size(at.center(), Vec2::splat(control::ICON));
                        menu_icons::paint(ui, at, icon, color);
                        let column = vec2(room.max(1.0), 0.0);
                        ui.allocate_ui_with_layout(column, Layout::top_down(Align::Min), |ui| {
                            ui.set_width(column.x);
                            ui.spacing_mut().item_spacing = vec2(control::GAP, message::GAP);
                            self.texts(ui);
                            let more = more(ui);
                            let below = action
                                .as_ref()
                                .filter(|_| beside.is_none())
                                .map(|button| button.width(ui).ceil().min(column.x));
                            let below = below.map(|width| {
                                ui.add_space(message::GAP);
                                ui.allocate_space(vec2(width, control::TOOLBAR)).1
                            });
                            (more, below)
                        })
                        .inner
                    })
                    .inner
                });
            let rect = shown.response.rect;
            let mut strip = rect;
            strip.max.x = rect.left() + message::STRIP;
            ui.painter().rect_filled(strip, message::STRIP / 2.0, color);
            let (more, below) = shown.inner;
            let place = below.or(beside.map(|width| {
                let left = rect.right() - message::PADDING - width;
                let top = rect.center().y - control::TOOLBAR / 2.0;
                Rect::from_min_size(pos2(left, top), vec2(width, control::TOOLBAR))
            }));
            let id = ui.unique_id().with("action");
            let button = action
                .zip(place)
                .map(|(button, place)| button.show_at(ui, id, place));
            (more, button)
        })
        .inner
    }

    fn texts(&self, ui: &mut Ui) {
        let live = self.tone.spoken().1;
        // The texts are announced and not the frame, which would say the action too.
        let say = |ui: &mut Ui, text: RichText| {
            let label = ui.add(Label::new(text).wrap().selectable(true));
            ui.ctx()
                .accesskit_node_builder(label.id, |node| node.set_live(live));
        };
        if let Some(title) = &self.title {
            let title = RichText::new(title)
                .size(text::BODY)
                .variation(b"wght", text::SEMIBOLD)
                .color(pal().ink);
            say(ui, title);
        }
        if self.text.is_empty() {
            return;
        }
        let (size, ink) = if self.title.is_some() {
            (text::SMALL, pal().muted)
        } else {
            (text::BODY, pal().ink)
        };
        let mut shown = RichText::new(self.text.trim_end()).size(size).color(ink);
        if self.code {
            shown = shown.monospace().size(text::SMALL);
        }
        match self.highest {
            Some(height) => {
                ScrollArea::vertical()
                    .max_height(height)
                    .min_scrolled_height(height)
                    .show(ui, |ui| say(ui, shown));
            }
            None => say(ui, shown),
        }
    }
}

#[cfg(test)]
mod tests;
