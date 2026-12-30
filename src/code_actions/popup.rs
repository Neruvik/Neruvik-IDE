//! Keyboard navigation and the quick-fix menu at the caret.

use super::{CodeActions, title};
use crate::App;
use crate::menu::{self, Item};
use egui::{Context, Key};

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
            .frame(menu::frame(&ctx.global_style()))
            .show(ctx, |ui| {
                menu::style(ui.style_mut());
                menu::caption(ui, &t!("code_actions.header"));
                egui::ScrollArea::vertical()
                    .max_height(262.0)
                    .show(ui, |ui| {
                        for (index, action) in self.code_actions.items.iter().enumerate() {
                            let (label, preferred) = title(action);
                            let entry = Item::new(label)
                                .strong(preferred)
                                .highlighted(index == self.code_actions.index);
                            if ui.add(entry).clicked() {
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
