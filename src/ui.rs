//! The main window: title bar, rail, side panels, editor, dock and status bar.

mod agent_panel;
mod dock;
pub(crate) mod editor;
mod rail;
mod sidebar;
pub(crate) mod statusbar;
mod titlebar;

use super::{pal, preferences, App, Context, Dock, Frame, Key, Operation, Stroke, Workspace};

use editor::editor_id;

impl App {
    pub(super) fn dialogs(&mut self, ctx: &Context) {
        if self.palette {
            let mut visible = true;
            egui::Window::new("Szukaj wszędzie")
                .open(&mut visible)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 98.0])
                .default_width(550.0)
                .collapsible(false)
                .resizable(false)
                .frame(
                    Frame::new()
                        .fill(pal().panel)
                        .corner_radius(12.0)
                        .stroke(Stroke::new(1.0_f32, pal().line))
                        .inner_margin(10.0),
                )
                .show(ctx, |ui| {
                    if let Some(item) = self.file_search(ui) {
                        self.perform_search(item, ctx);
                    }
                });
            self.palette &= visible;
        }
        if self.scratch_dialog {
            let mut visible = true;
            egui::Window::new("Nowy scratch")
                .open(&mut visible)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label("Nazwa z rozszerzeniem języka");
                    let input = ui.text_edit_singleline(&mut self.scratch);
                    if ui.button("Utwórz").clicked()
                        || (input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)))
                    {
                        if let Some(workspace) = &self.workspace {
                            match workspace.project.create_scratch(self.scratch.trim()) {
                                Ok(path) => {
                                    self.open_tab(&path);
                                    self.scratch_dialog = false;
                                }
                                Err(error) => {
                                    self.status = format!("Scratch: {error}");
                                }
                            }
                        }
                    }
                });
            self.scratch_dialog &= visible;
        }
        if self.confirm_close {
            egui::Window::new("Niezapisane zmiany")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Otwarte pliki zawierają niezapisane zmiany.");
                    if ui.button("Wróć do edytora").clicked() {
                        self.confirm_close = false;
                    }
                    if ui.button("Zamknij bez zapisu").clicked() {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
        }
    }

    pub(super) fn shortcuts(&mut self, ctx: &Context) {
        // Before the global keys: ⌘/Ctrl+K would otherwise also take ⌘/Ctrl+Shift+K.
        if let Some(index) = self.active.filter(|_| self.tool.is_none()) {
            self.line_edited |= self.line_shortcuts(ctx, index);
        }
        // The shell owns Ctrl keys and Escape; on macOS the Command shortcuts still work.
        let shell = ctx.memory(|memory| memory.has_focus(egui::Id::new("kern-shell")));
        // egui ignores extra Shift and Alt when matching, so Shift variants come first.
        for (modifiers, key) in [
            (egui::Modifiers::COMMAND, Key::K),
            (egui::Modifiers::COMMAND, Key::P),
            (egui::Modifiers::COMMAND, Key::J),
            (egui::Modifiers::COMMAND, Key::Comma),
            (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::S),
            (egui::Modifiers::COMMAND, Key::S),
            (egui::Modifiers::COMMAND, Key::Enter),
            (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::F),
            (egui::Modifiers::COMMAND, Key::F),
            (egui::Modifiers::COMMAND, Key::W),
            (egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::Tab),
            (egui::Modifiers::CTRL, Key::Tab),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::OpenBracket,
            ),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::CloseBracket,
            ),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::OpenCurlyBracket,
            ),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::CloseCurlyBracket,
            ),
            (egui::Modifiers::COMMAND, Key::OpenBracket),
            (egui::Modifiers::COMMAND, Key::CloseBracket),
            (egui::Modifiers::COMMAND, Key::Num1),
            (egui::Modifiers::COMMAND, Key::Num2),
            (egui::Modifiers::COMMAND, Key::Num3),
            (egui::Modifiers::COMMAND, Key::Num4),
            (egui::Modifiers::COMMAND, Key::Num5),
            (egui::Modifiers::COMMAND, Key::Num6),
            (egui::Modifiers::COMMAND, Key::Num7),
            (egui::Modifiers::COMMAND, Key::Num8),
            (egui::Modifiers::COMMAND, Key::Num9),
            (egui::Modifiers::COMMAND, Key::L),
            (egui::Modifiers::CTRL, Key::G),
            (egui::Modifiers::NONE, Key::F2),
            (egui::Modifiers::CTRL, Key::Space),
            (egui::Modifiers::SHIFT, Key::F10),
            (egui::Modifiers::SHIFT, Key::F12),
            (egui::Modifiers::CTRL | egui::Modifiers::ALT, Key::H),
            (egui::Modifiers::NONE, Key::F12),
            (egui::Modifiers::NONE, Key::Escape),
        ] {
            let mac_command = cfg!(target_os = "macos") && modifiers.command;
            if shell && !mac_command && key != Key::F10 {
                continue;
            }
            if !ctx.input_mut(|input| input.consume_key(modifiers, key)) {
                continue;
            }
            match key {
                Key::K | Key::P => {
                    self.palette = !self.palette;
                    self.palette_focus = self.palette;
                }
                Key::S if modifiers.shift => self.open_shelves(),
                Key::S => self.save(),
                Key::Comma => self.open_preferences(preferences::Page::Editor),
                Key::J => {
                    self.dock = match self.dock {
                        Some(_) => None,
                        None => Some(self.last_dock),
                    };
                    self.git.wanted |= self.dock == Some(Dock::Git);
                }
                Key::Enter
                    if ctx.memory(|memory| memory.has_focus(egui::Id::new("agent-prompt"))) =>
                {
                    if !self.prompt.trim().is_empty() && self.agent_job.is_none() {
                        self.send_agent(ctx);
                    }
                }
                Key::Enter => {
                    if self.active.is_some_and(|index| {
                        let id = editor_id(
                            self.workspace.as_ref().map(Workspace::root),
                            &self.tabs[index].relative,
                        );
                        ctx.memory(|memory| memory.has_focus(id))
                    }) {
                        self.execute_elastic_tab(ctx);
                        self.execute_http_tab(ctx);
                        self.execute_sql_tab(ctx);
                    }
                }
                Key::F if modifiers.shift => {
                    if self.search.open {
                        self.search.open = false;
                    } else {
                        self.palette = false;
                        let selection = self
                            .selected_text(ctx)
                            .filter(|text| !text.contains('\n') && text.trim().len() > 1);
                        self.open_project_search(ctx, selection);
                    }
                }
                Key::F => self.find_open = !self.find_open,
                Key::W => self.close_current(),
                Key::Tab => self.cycle_tab(if modifiers.shift { -1 } else { 1 }),
                Key::OpenBracket | Key::OpenCurlyBracket if modifiers.shift => self.cycle_tab(-1),
                Key::CloseBracket | Key::CloseCurlyBracket if modifiers.shift => self.cycle_tab(1),
                Key::OpenBracket => self.go_back(true),
                Key::CloseBracket => self.go_back(false),
                Key::Num1 => self.tab_number(1),
                Key::Num2 => self.tab_number(2),
                Key::Num3 => self.tab_number(3),
                Key::Num4 => self.tab_number(4),
                Key::Num5 => self.tab_number(5),
                Key::Num6 => self.tab_number(6),
                Key::Num7 => self.tab_number(7),
                Key::Num8 => self.tab_number(8),
                Key::Num9 => self.tab_number(9),
                Key::L | Key::G => self.open_goto(ctx),
                Key::F2 => self.open_rename(ctx),
                Key::Space => self.request(Operation::Complete, ctx, false),
                Key::F10 => self.run_task(ctx),
                Key::H => self.request(Operation::CallHierarchy, ctx, false),
                Key::F12 => self.request(
                    if modifiers.shift {
                        Operation::References
                    } else {
                        Operation::Definition
                    },
                    ctx,
                    false,
                ),
                Key::Escape => {
                    self.palette = false;
                    self.search.open = false;
                    self.scratch_dialog = false;
                    self.goto_open = false;
                    self.rename_open = false;
                    self.reset_suggestions();
                }
                _ => {}
            }
        }
        self.double_shift(ctx);
        let editor_focused = self.active.is_some_and(|index| {
            let id = editor_id(
                self.workspace.as_ref().map(Workspace::root),
                &self.tabs[index].relative,
            );
            ctx.memory(|memory| memory.has_focus(id))
        });
        if editor_focused && !self.completions.is_empty() {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                self.completion_index = (self.completion_index + 1) % self.completions.len();
                self.completion_scroll_to_selection = true;
            }
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                self.completion_index =
                    (self.completion_index + self.completions.len() - 1) % self.completions.len();
                self.completion_scroll_to_selection = true;
            }
            if ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, Key::Tab)
                    || input.consume_key(egui::Modifiers::NONE, Key::Enter)
            }) {
                self.insert_completion(self.completion_index);
            }
        }
    }
}
