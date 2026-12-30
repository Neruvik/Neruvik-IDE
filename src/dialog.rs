//! The dialogs of the IDE, which behave like those of the operating system.
//!
//! [`Confirm`] is a question with its buttons, and with fields if it needs an answer in words.
//! [`Surface`] is for a dialog with a layout of its own. Both cover the window with a backdrop,
//! close with Escape, and give the keyboard back to what had it before.

use egui::{
    Context, Id, Key, Layout, Margin, Modifiers, Rect, Response, RichText, Sense, Stroke, Ui, vec2,
};

use crate::button::ActionButton;
use crate::pal;
use crate::text_field::TextField;
use crate::theme::{control, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

const WIDTH: f32 = 420.0;
const ICON: f32 = 22.0;
/// The room between the edge of a dialog and its content.
pub(crate) const PADDING: i8 = 18;
/// The room above the buttons.
const ABOVE_BUTTONS: i8 = 14;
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
    alternative_hint: Option<String>,
    cancel: String,
    tone: Tone,
    icon: MenuIcon,
    enabled: bool,
    width: f32,
    sticky: bool,
    beside: bool,
}

/// A dialog with a layout of its own, such as one with several panes.
pub(crate) struct Surface {
    id: Id,
    name: String,
    alert: bool,
    width: f32,
    margin: Margin,
    sticky: bool,
    beside: bool,
}

impl Surface {
    pub(crate) fn new(id: &'static str, width: f32) -> Self {
        Self {
            id: Id::unique(id),
            name: String::new(),
            alert: false,
            width,
            margin: Margin::same(PADDING),
            sticky: false,
            beside: false,
        }
    }

    /// What a screen reader calls the dialog: the title at its top.
    pub(crate) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The layout reaches the edges of the dialog.
    pub(crate) fn flush(mut self) -> Self {
        self.margin = Margin::ZERO;
        self
    }

    /// A click outside does not close it, so that nothing typed is lost by accident.
    pub(crate) fn sticky(mut self) -> Self {
        self.sticky = true;
        self
    }

    /// Draws it over the window without covering what is behind it. It leaves the keyboard alone:
    /// the person can be in the middle of a sentence.
    fn show_beside<T>(
        self,
        ctx: &Context,
        layout: impl FnOnce(&mut Ui, &mut Form) -> Option<T>,
    ) -> Option<T> {
        let mut form = Form {
            settled: true,
            ..Form::default()
        };
        #[expect(clippy::disallowed_methods, reason = "this is the shared dialog")]
        let window = egui::Window::new(self.name.as_str())
            .id(self.id)
            .title_bar(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(self.frame(ctx));
        let shown = window.show(ctx, |ui| {
            self.set_width(ui);
            self.describe(ui);
            layout(ui, &mut form)
        });
        shown?.inner?
    }

    fn frame(&self, ctx: &Context) -> egui::Frame {
        egui::Frame::new()
            .fill(pal().card)
            .stroke(Stroke::new(1.0_f32, pal().line))
            .corner_radius(radius::WINDOW)
            .inner_margin(self.margin)
            .shadow(ctx.global_style().visuals.window_shadow)
    }

    fn set_width(&self, ui: &mut Ui) {
        let most = (ui.ctx().content_rect().width() - MARGIN).max(120.0);
        ui.set_width(self.width.min(most));
    }

    /// Gives the node of the dialog, around the content, its name and its role.
    fn describe(&self, ui: &Ui) {
        let stack = ui.stack();
        let mut around = stack.iter();
        let kinds = [Some(egui::UiKind::Modal), Some(egui::UiKind::Window)];
        let Some(dialog) = around.find(|ui| kinds.contains(&ui.kind())) else {
            return;
        };
        ui.ctx().accesskit_node_builder(dialog.unique_id, |node| {
            node.set_role(if self.alert {
                egui::accesskit::Role::AlertDialog
            } else {
                egui::accesskit::Role::Dialog
            });
            if !self.name.is_empty() {
                node.set_label(self.name.as_str());
            }
        });
    }

    /// Draws the dialog. Returns what `layout` does, or `dismissed` when the person closes it
    /// with Escape or a click outside. An answer does not have to close the dialog: it stays open
    /// for as long as it is shown.
    pub(crate) fn show<T>(
        self,
        ctx: &Context,
        dismissed: T,
        layout: impl FnOnce(&mut Ui, &mut Form) -> Option<T>,
    ) -> Option<T> {
        if self.beside {
            return self.show_beside(ctx, layout);
        }
        let pass = ctx.cumulative_pass_nr();
        let settled = ctx
            .data(|data| data.get_temp::<Opened>(self.id))
            .is_some_and(|opened| opened.settled && opened.pass + 1 >= pass);
        let mut form = Form {
            settled,
            ..Form::default()
        };
        // One dialog can follow or cover another: the keyboard goes back to what was before all.
        let before = ctx
            .data(|data| data.get_temp::<Keyboard>(keyboard_id()))
            .map_or_else(
                || ctx.memory(egui::Memory::focused),
                |keyboard| keyboard.before,
            );
        #[expect(clippy::disallowed_methods, reason = "this is the shared dialog")]
        let modal = egui::Modal::new(self.id).frame(self.frame(ctx));
        let modal = modal.show(ctx, |ui| {
            self.set_width(ui);
            self.describe(ui);
            layout(ui, &mut form)
        });
        let escape = || {
            modal.is_top_modal
                && !modal.any_popup_open
                && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
        };
        let outside = !self.sticky && modal.backdrop_response.clicked();
        let answer = modal
            .inner
            .or_else(|| (outside || escape()).then_some(dismissed));
        let keyboard = Keyboard {
            before,
            answered: answer.is_some(),
        };
        if keyboard.answered {
            ctx.request_repaint();
        }
        ctx.data_mut(|data| {
            data.insert_temp(keyboard_id(), keyboard);
            data.insert_temp(
                self.id,
                Opened {
                    pass,
                    settled: form.settled,
                },
            );
        });
        answer
    }
}

/// What a dialog remembers from one pass to the next.
#[derive(Clone, Copy)]
struct Opened {
    /// The pass it was last shown in: after a gap it is opened anew.
    pass: u64,
    /// Whether the first widget got the focus, which then belongs to the person.
    settled: bool,
}

/// How the content of a dialog takes part in the keyboard.
#[derive(Default)]
pub(crate) struct Form {
    settled: bool,
    /// Something in the content has the focus at first, so the buttons leave it alone.
    claimed: bool,
    submitted: bool,
}

impl Form {
    /// Gives this widget the focus when the dialog opens.
    pub(crate) fn first(&mut self, response: &Response) {
        self.claimed = true;
        if !self.settled && response.sense.is_focusable() {
            self.settled = response.has_focus();
            response.request_focus();
        }
    }

    /// A field with one line, which has the focus at first. Enter confirms the dialog.
    pub(crate) fn line(&mut self, ui: &mut Ui, field: TextField<'_>) {
        let response = ui.add(field);
        self.first(&response);
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            self.submitted = true;
            // The dialog stays open when the text is not accepted.
            response.request_focus();
        }
    }

    /// A field with several lines, which has the focus at first. ⌘/Ctrl+Enter confirms the
    /// dialog.
    pub(crate) fn text(&mut self, ui: &mut Ui, field: TextField<'_>) {
        self.submitted |= ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
        let response = ui.add(field);
        self.first(&response);
    }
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
            alternative_hint: None,
            cancel: t!("common.cancel").into_owned(),
            tone: Tone::Question,
            icon: MenuIcon::CircleAlert,
            enabled: true,
            width: WIDTH,
            sticky: false,
            beside: false,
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

    /// What the third button does, in a tooltip.
    pub(crate) fn alternative_hint(mut self, hint: impl Into<String>) -> Self {
        self.alternative_hint = Some(hint.into());
        self
    }

    /// Another label for the button that cancels.
    pub(crate) fn cancel(mut self, label: impl Into<String>) -> Self {
        self.cancel = label.into();
        self
    }

    /// Another icon than the exclamation mark, for a dialog that does not warn.
    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = icon;
        self
    }

    /// Whether it can be confirmed now. Cancelling is always possible.
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The question comes from something that waits in the background, so the person can go on
    /// working and answer later. It does not cover the window, and takes no key and no focus.
    pub(crate) fn beside(mut self) -> Self {
        self.beside = true;
        self
    }

    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Draws the dialog with `details` below the question. Returns the answer in the frame it is
    /// given.
    pub(crate) fn show(self, ctx: &Context, details: impl FnOnce(&mut Ui)) -> Option<Answer> {
        self.draw(ctx, |ui, _| details(ui))
    }

    /// Like [`Confirm::show`], with fields to fill in. A click outside does not close it.
    pub(crate) fn show_form(
        mut self,
        ctx: &Context,
        fields: impl FnOnce(&mut Ui, &mut Form),
    ) -> Option<Answer> {
        self.sticky = true;
        self.draw(ctx, fields)
    }

    fn draw(self, ctx: &Context, content: impl FnOnce(&mut Ui, &mut Form)) -> Option<Answer> {
        let surface = Surface {
            id: self.id,
            sticky: self.sticky,
            beside: self.beside,
            alert: self.tone == Tone::Danger,
            ..Surface::new("confirm", self.width).name(&self.title)
        };
        surface.show(ctx, Answer::Cancel, |ui, form| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                self.paint_icon(ui);
                ui.vertical(|ui| {
                    heading(ui, &self.title);
                    ui.add_space(4.0);
                    content(ui, form);
                });
            });
            let clicked = self.buttons(ui, form);
            clicked.or((form.submitted && self.enabled).then_some(Answer::Confirm))
        })
    }

    fn paint_icon(&self, ui: &mut Ui) {
        let color = match self.tone {
            Tone::Question => pal().accent,
            Tone::Caution => pal().amber,
            Tone::Danger => pal().error,
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ICON, ICON), Sense::hover());
        menu_icons::paint(
            ui,
            Rect::from_center_size(rect.center(), rect.size()),
            self.icon,
            color,
        );
    }

    fn buttons(&self, ui: &mut Ui, form: &mut Form) -> Option<Answer> {
        let order = [Answer::Confirm, Answer::Alternative, Answer::Cancel];
        let claimed = form.claimed;
        let first = if self.tone == Tone::Question {
            Answer::Confirm
        } else {
            Answer::Cancel
        };
        let mut answer = None;
        buttons(ui, |ui| {
            for choice in from_right(ui.ctx(), order) {
                let Some(response) = self.button(ui, choice) else {
                    continue;
                };
                if choice == first && !claimed {
                    form.first(&response);
                }
                if response.clicked() {
                    answer = Some(choice);
                }
            }
        });
        answer
    }

    fn button(&self, ui: &mut Ui, choice: Answer) -> Option<Response> {
        let button = match choice {
            Answer::Cancel => ActionButton::secondary(&self.cancel),
            Answer::Alternative => ActionButton::secondary(self.alternative.as_deref()?),
            Answer::Confirm if self.tone == Tone::Danger => {
                ActionButton::danger(&self.action).enabled(self.enabled)
            }
            Answer::Confirm => ActionButton::primary(&self.action).enabled(self.enabled),
        };
        let response = ui.add(button);
        Some(match &self.alternative_hint {
            Some(hint) if choice == Answer::Alternative => response.on_hover_text(hint),
            _ => response,
        })
    }
}

/// Buttons in the order they are added from the right: Windows ends with the one that cancels, the
/// others with the action. `buttons` starts with the action.
pub(crate) fn from_right<T, const N: usize>(ctx: &Context, mut buttons: [T; N]) -> [T; N] {
    if ctx.os() == egui::os::OperatingSystem::Windows {
        buttons.reverse();
    }
    buttons
}

/// The title at the top of a dialog.
pub(crate) fn heading(ui: &mut Ui, title: &str) {
    let title = RichText::new(title).size(text::HEADING).strong();
    ui.add(egui::Label::new(title.color(pal().ink)).wrap());
}

/// The bottom row of a dialog with margins. Add the buttons in the order of [`from_right`].
pub(crate) fn buttons<R>(ui: &mut Ui, row: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(f32::from(ABOVE_BUTTONS));
    // One row high: a window beside the work has more room below it.
    let size = vec2(ui.available_width(), control::HEIGHT);
    let layout = Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().item_spacing.x = control::GAP;
        row(ui)
    })
    .inner
}

/// The bottom row of a [`Surface::flush`] dialog, with the room around it that [`Confirm`] has.
/// Lay the buttons out from the right, in the order of [`from_right`].
pub(crate) fn footer<R>(ui: &mut Ui, row: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(Margin {
            top: ABOVE_BUTTONS,
            ..Margin::same(PADDING)
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = control::GAP;
            ui.horizontal(row).inner
        })
        .inner
}

/// Who had the keyboard before the first dialog opened, and gets it back after the last one.
#[derive(Clone, Copy)]
struct Keyboard {
    before: Option<Id>,
    /// The dialog got an answer, so it may be gone in the next pass.
    answered: bool,
}

fn keyboard_id() -> Id {
    Id::unique("dialog-keyboard")
}

/// Gives the keyboard back once no dialog is open. Call it at the start of each frame: egui keeps
/// the focus from what is behind a dialog for one more frame.
pub(crate) fn give_keyboard_back(ctx: &Context) {
    let Some(keyboard) = ctx.data(|data| data.get_temp::<Keyboard>(keyboard_id())) else {
        return;
    };
    if ctx.memory(|memory| memory.top_modal_layer().is_some()) {
        if keyboard.answered {
            ctx.request_repaint();
        }
        return;
    }
    ctx.data_mut(|data| data.remove::<Keyboard>(keyboard_id()));
    // The answer can have opened something that took the keyboard.
    if let Some(before) = keyboard.before {
        ctx.memory_mut(|memory| {
            if memory.focused().is_none() {
                memory.request_focus(before);
            }
        });
    }
}

#[cfg(test)]
mod tests;
