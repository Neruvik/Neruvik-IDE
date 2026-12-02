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
        for (modifiers, key) in shortcut_keys() {
            let mac_command = cfg!(target_os = "macos") && modifiers.command;
            if shell && !mac_command && key != Key::F10 {
                continue;
            }
            if ctx.input_mut(|input| input.consume_key(modifiers, key)) {
                self.shortcut(modifiers, key, ctx);
            }
        }
        self.double_shift(ctx);
        if self.editor_focused(ctx) && !self.completions.is_empty() {
            self.completion_keys(ctx);
        }
    }

    fn shortcut(&mut self, modifiers: egui::Modifiers, key: Key, ctx: &Context) {
        if let Some(number) = digit(key) {
            self.tab_number(number);
            return;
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
            Key::Enter if ctx.memory(|memory| memory.has_focus(egui::Id::new("agent-prompt"))) => {
                if !self.prompt.trim().is_empty() && self.agent_job.is_none() {
                    self.send_agent(ctx);
                }
            }
            Key::Enter => {
                if self.editor_focused(ctx) {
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
            Key::L | Key::G => self.open_goto(ctx),
            Key::F2 => self.open_rename(ctx),
            Key::Space => self.request(Operation::Complete, ctx, false),
            Key::F10 => self.run_task(ctx),
            Key::H => self.request(Operation::CallHierarchy, ctx, false),
            Key::F12 if modifiers.shift => self.request(Operation::References, ctx, false),
            Key::F12 => self.request(Operation::Definition, ctx, false),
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

    fn editor_focused(&self, ctx: &Context) -> bool {
        self.active.is_some_and(|index| {
            let id = editor_id(
                self.workspace.as_ref().map(Workspace::root),
                &self.tabs[index].relative,
            );
            ctx.memory(|memory| memory.has_focus(id))
        })
    }

    /// Arrows move through the completion list; Tab or Enter inserts the selected one.
    fn completion_keys(&mut self, ctx: &Context) {
        let count = self.completions.len();
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
            self.completion_index = (self.completion_index + 1) % count;
            self.completion_scroll_to_selection = true;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
            self.completion_index = (self.completion_index + count - 1) % count;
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

/// Every global shortcut, in matching order. egui ignores extra Shift and Alt when
/// matching, so the Shift variants come first.
fn shortcut_keys() -> Vec<(egui::Modifiers, Key)> {
    use egui::Modifiers as M;
    let command_shift = M::COMMAND | M::SHIFT;
    let mut keys = vec![
        (M::COMMAND, Key::K),
        (M::COMMAND, Key::P),
        (M::COMMAND, Key::J),
        (M::COMMAND, Key::Comma),
        (command_shift, Key::S),
        (M::COMMAND, Key::S),
        (M::COMMAND, Key::Enter),
        (command_shift, Key::F),
        (M::COMMAND, Key::F),
        (M::COMMAND, Key::W),
        (M::CTRL | M::SHIFT, Key::Tab),
        (M::CTRL, Key::Tab),
        (command_shift, Key::OpenBracket),
        (command_shift, Key::CloseBracket),
        (command_shift, Key::OpenCurlyBracket),
        (command_shift, Key::CloseCurlyBracket),
        (M::COMMAND, Key::OpenBracket),
        (M::COMMAND, Key::CloseBracket),
    ];
    keys.extend(DIGITS.iter().map(|&key| (M::COMMAND, key)));
    keys.extend([
        (M::COMMAND, Key::L),
        (M::CTRL, Key::G),
        (M::NONE, Key::F2),
        (M::CTRL, Key::Space),
        (M::SHIFT, Key::F10),
        (M::SHIFT, Key::F12),
        (M::CTRL | M::ALT, Key::H),
        (M::NONE, Key::F12),
        (M::NONE, Key::Escape),
    ]);
    keys
}

/// The number keys that pick a tab, 1 to 9.
const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

fn digit(key: Key) -> Option<usize> {
    DIGITS
        .iter()
        .position(|&digit| digit == key)
        .map(|index| index + 1)
}
