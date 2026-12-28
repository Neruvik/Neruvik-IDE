//! The question before something is closed, discarded or deleted: one dialog for the whole IDE,
//! which behaves like those of the operating system.
//!
//! It covers the window with a backdrop, has its buttons in the order of the platform, and works
//! from the keyboard: Escape cancels and Enter presses the button with the focus.

use egui::{Context, Id, Layout, Margin, Rect, Response, RichText, Sense, Stroke, Ui, vec2};

use crate::pal;
use crate::ui::menu_icons::{self, MenuIcon};

const WIDTH: f32 = 420.0;
const ICON: f32 = 22.0;
/// What stays free beside the dialog in a narrow window.
const MARGIN: f32 = 48.0;

/// What the person decided.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Answer {
    Confirm,
    /// The button of [`Confirm::alternative`].
    Alternative,
    Cancel,
}

/// How much is at stake. It decides the colors and which button has the focus at first.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Tone {
    /// Nothing is lost: Enter confirms.
    Question,
    /// Confirming needs a decision: Enter cancels.
    Caution,
    /// Something is lost: Enter cancels, and the button is red.
    Danger,
}

/// A question with a button that does it and one that cancels.
pub(crate) struct Confirm {
    id: Id,
    title: String,
    action: String,
    alternative: Option<String>,
    cancel: String,
    tone: Tone,
    width: f32,
}

/// What a dialog remembers from one pass to the next.
#[derive(Clone, Copy)]
struct Opened {
    /// The pass it was last shown in: after a gap it is opened anew.
    pass: u64,
    /// Whether the first button got the focus, which then belongs to the person.
    settled: bool,
    /// Who had the keyboard before, and gets it back.
    before: Option<Id>,
}

impl Confirm {
    pub(crate) fn new(
        id: &'static str,
        title: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            id: Id::unique(id),
            title: title.into(),
            action: action.into(),
            alternative: None,
            cancel: t!("common.cancel").into_owned(),
            tone: Tone::Question,
            width: WIDTH,
        }
    }

    /// Confirming destroys something.
    pub(crate) fn danger(mut self) -> Self {
        self.tone = Tone::Danger;
        self
    }

    /// Confirming destroys nothing, but should not happen by pressing Enter too soon.
    pub(crate) fn caution(mut self) -> Self {
        self.tone = Tone::Caution;
        self
    }

    /// A third button, between the other two.
    pub(crate) fn alternative(mut self, label: impl Into<String>) -> Self {
        self.alternative = Some(label.into());
        self
    }

    /// Another label for the button that cancels.
    pub(crate) fn cancel(mut self, label: impl Into<String>) -> Self {
        self.cancel = label.into();
        self
    }

    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Draws the dialog with `details` below the question. Returns the answer in the frame it is
    /// given.
    pub(crate) fn show(self, ctx: &Context, details: impl FnOnce(&mut Ui)) -> Option<Answer> {
        let mut opened = self.opened(ctx);
        let modal = egui::Modal::new(self.id).frame(frame(ctx)).show(ctx, |ui| {
            ui.set_width(
                self.width
                    .min((ctx.content_rect().width() - MARGIN).max(120.0)),
            );
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                self.icon(ui);
                ui.vertical(|ui| {
                    let title = RichText::new(&self.title).size(15.0).strong();
                    ui.add(egui::Label::new(title.color(pal().ink)).wrap());
                    ui.add_space(4.0);
                    details(ui);
                });
            });
            ui.add_space(14.0);
            self.buttons(ui, &mut opened)
        });
        let answer = modal
            .inner
            .or_else(|| modal.should_close().then_some(Answer::Cancel));
        if answer.is_some() {
            ctx.data_mut(|data| data.remove::<Opened>(self.id));
            if let Some(before) = opened.before {
                ctx.data_mut(|data| data.insert_temp(waiting_id(), before));
            }
            ctx.request_repaint();
        } else {
            ctx.data_mut(|data| data.insert_temp(self.id, opened));
        }
        answer
    }

    fn opened(&self, ctx: &Context) -> Opened {
        let pass = ctx.cumulative_pass_nr();
        ctx.data(|data| data.get_temp::<Opened>(self.id))
            .filter(|opened| opened.pass + 1 >= pass)
            .map_or_else(
                || Opened {
                    pass,
                    settled: false,
                    before: ctx.memory(egui::Memory::focused),
                },
                |opened| Opened { pass, ..opened },
            )
    }

    fn icon(&self, ui: &mut Ui) {
        let color = match self.tone {
            Tone::Question => pal().accent,
            Tone::Caution => pal().amber,
            Tone::Danger => pal().error,
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ICON, ICON), Sense::hover());
        menu_icons::paint(
            ui,
            Rect::from_center_size(rect.center(), rect.size()),
            MenuIcon::CircleAlert,
            color,
        );
    }

    fn buttons(&self, ui: &mut Ui, opened: &mut Opened) -> Option<Answer> {
        // From the right: Windows ends with Cancel, the others with the action.
        let mut order = [Answer::Confirm, Answer::Alternative, Answer::Cancel];
        if ui.ctx().os() == egui::os::OperatingSystem::Windows {
            order.reverse();
        }
        let first = if self.tone == Tone::Question {
            Answer::Confirm
        } else {
            Answer::Cancel
        };
        let mut answer = None;
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().button_padding.x = 14.0;
            for choice in order {
                let Some(response) = self.button(ui, choice) else {
                    continue;
                };
                if choice == first && !opened.settled {
                    opened.settled = response.has_focus();
                    response.request_focus();
                }
                if response.has_focus() {
                    ui.painter().rect_stroke(
                        response.rect.expand(2.0),
                        10.0,
                        Stroke::new(2.0_f32, pal().accent_line),
                        egui::StrokeKind::Outside,
                    );
                }
                if response.clicked() {
                    answer = Some(choice);
                }
            }
        });
        answer
    }

    fn button(&self, ui: &mut Ui, choice: Answer) -> Option<Response> {
        let response = match choice {
            Answer::Cancel => ui.button(&self.cancel),
            Answer::Alternative => ui.button(self.alternative.as_deref()?),
            Answer::Confirm => {
                let button = egui::Button::new(&self.action);
                if self.tone == Tone::Danger {
                    ui.add(crate::theme::danger(button))
                } else {
                    ui.add(crate::theme::primary(button))
                }
            }
        };
        Some(response)
    }
}

/// Who gets the keyboard back once no dialog is open.
fn waiting_id() -> Id {
    Id::unique("confirm-keyboard-back")
}

/// Gives the keyboard back to what had it before a question was answered. Call it at the start of
/// each frame: egui keeps the focus from what is behind a dialog for one more frame.
pub(crate) fn give_keyboard_back(ctx: &Context) {
    let Some(before) = ctx.data(|data| data.get_temp::<Id>(waiting_id())) else {
        return;
    };
    if ctx.memory(|memory| memory.top_modal_layer().is_some()) {
        ctx.request_repaint();
        return;
    }
    ctx.data_mut(|data| data.remove::<Id>(waiting_id()));
    // The answer can have opened something that took the keyboard.
    ctx.memory_mut(|memory| {
        if memory.focused().is_none() {
            memory.request_focus(before);
        }
    });
}

/// The surface of a dialog without a title bar.
pub(crate) fn frame(ctx: &Context) -> egui::Frame {
    egui::Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(12)
        .inner_margin(Margin::same(18))
        .shadow(ctx.global_style().visuals.window_shadow)
}

#[cfg(test)]
mod tests;
