//! Keyboard navigation and the quick-fix menu at the caret.

use super::{CodeActions, title};
use crate::{App, pal};
use egui::{Color32, Context, Frame, Key, RichText, Stroke};

impl App {
    /// Arrows, Enter and Escape while the fixes are on screen, before the editor sees
    /// them.
    pub(crate) fn code_action_keys(&mut self, ctx: &Context) {
        let count = self.code_actions.items.len();
        if count == 0 {
            return;
        }
        let (down, up, enter, escape) = ctx.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                input.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                input.consume_key(egui::Modifiers::NONE, Key::Enter),
                input.consume_key(egui::Modifiers::NONE, Key::Escape),
            )
        });
        if down {
            self.code_actions.index = (self.code_actions.index + 1) % count;
        }
        if up {
            self.code_actions.index = (self.code_actions.index + count - 1) % count;
        }
        if escape {
            self.code_actions = CodeActions::default();
        } else if enter {
            self.run_code_action(self.code_actions.index);
        }
    }

    /// The fixes at the caret.
    pub(crate) fn code_actions_popup(&mut self, ctx: &Context, caret: egui::Pos2) {
        if self.code_actions.items.is_empty() {
            return;
        }
        let mut choose = None;
        egui::Window::new(t!("code_actions.title"))
            .id(egui::Id::unique("code-actions"))
            .fixed_pos(caret + egui::vec2(0.0, 4.0))
            .constrain(true)
            .title_bar(false)
            .movable(false)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal().panel)
                    .corner_radius(10.0)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(5.0)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(90),
                    }),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(t!("code_actions.header"))
                        .size(11.5)
                        .color(pal().muted),
                );
                egui::ScrollArea::vertical()
                    .max_height(262.0)
                    .show(ui, |ui| {
                        for (index, action) in self.code_actions.items.iter().enumerate() {
                            let (label, preferred) = title(action);
                            let mut text = RichText::new(label).size(12.5);
                            if preferred {
                                text = text.strong();
                            }
                            if ui
                                .selectable_label(index == self.code_actions.index, text)
                                .clicked()
                            {
                                choose = Some(index);
                            }
                        }
                    });
            });
        if let Some(index) = choose {
            self.run_code_action(index);
        }
    }
}
