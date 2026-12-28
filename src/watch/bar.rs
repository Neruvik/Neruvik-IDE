//! The bar over a file that changed or went away outside the editor.

use super::Outside;
use crate::button::ActionButton;
use crate::ui::editor::{FileClose, TabActions};
use crate::{App, Context, Ui, pal};
use egui::RichText;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Reload,
    Keep,
    Compare,
    SaveAgain,
    Close,
}

impl Choice {
    fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Reload => t!("watch.action.reload"),
            Self::Keep => t!("watch.action.keep"),
            Self::Compare => t!("watch.action.compare"),
            Self::SaveAgain => t!("watch.action.save_again"),
            Self::Close => t!("watch.action.close"),
        }
    }
}

/// What the bar says, and what it offers.
fn content(outside: &Outside) -> (String, &'static [Choice]) {
    match outside {
        Outside::Changed(_) => (
            t!("watch.changed").into_owned(),
            &[Choice::Reload, Choice::Keep, Choice::Compare],
        ),
        Outside::Deleted => (
            t!("watch.deleted").into_owned(),
            &[Choice::SaveAgain, Choice::Close],
        ),
        Outside::Unreadable(reason) => (
            t!("watch.unreadable", reason = reason).into_owned(),
            &[Choice::Reload, Choice::Close],
        ),
    }
}

impl App {
    /// Asks what to do about a file that changed outside the editor. True once that is decided
    /// and the person goes on with the text.
    pub(crate) fn outside_bar(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        index: usize,
        actions: &mut TabActions,
    ) -> bool {
        let Some(outside) = &self.tabs[index].outside else {
            return false;
        };
        let (text, choices) = content(outside);
        let mut chosen = None;
        egui::Frame::new()
            .fill(pal().amber.gamma_multiply(0.12))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(text).size(12.0).color(pal().ink));
                    for choice in choices {
                        if ui
                            .add(ActionButton::secondary(choice.label()).toolbar())
                            .clicked()
                        {
                            chosen = Some(*choice);
                        }
                    }
                });
            });
        match chosen {
            Some(Choice::Reload) => self.reload_outside(index, ctx),
            Some(Choice::Keep) => self.keep_mine(index),
            Some(Choice::Compare) => self.compare_outside(index),
            Some(Choice::SaveAgain) => self.save_deleted(index, ctx),
            // Closing it now would take the tab away while its pane is drawn.
            Some(Choice::Close) => actions.close = Some(FileClose::One(index)),
            None => return false,
        }
        ctx.request_repaint();
        !matches!(chosen, Some(Choice::Compare | Choice::Close))
    }
}
