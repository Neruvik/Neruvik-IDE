//! The main window: title bar, rail, side panels, editor, dock and status bar.

mod agent_inputs;
mod agent_panel;
pub(crate) mod breakpoint;
mod conversation;
mod debug_panel;
mod dock;
pub(crate) mod editor;
mod highlight;
pub(crate) use editor::CODE_THEME;
#[cfg(test)]
pub(crate) use highlight::timings as text_timings;
pub(crate) use highlight::{colored_lines, colored_text};
pub(crate) mod commit_menu;
pub(crate) mod menu_icons;
pub(crate) mod menu_list;
mod output_tabs;
pub(crate) mod panel_icons;
mod panes;
pub(crate) mod parts;
mod problem_card;
mod problem_rows;
mod rail;
pub(super) mod references;
mod results;
mod run_panel;
mod sidebar;
pub(crate) mod statusbar;
mod tasks_panel;
mod tests_panel;
pub(crate) use results::{ResultsView, agent_button, error_mark};
pub(crate) use run_panel::RunPanel;
mod terminal_panel;
mod titlebar;
pub(crate) mod tool_windows;
pub(crate) mod tree_menu;

use super::{App, Closing, Context, Dock, Key, Operation, Workspace, preferences};
use crate::checkbox::Checkbox;
use crate::text_field::TextField;

use crate::dialog::{Answer, Confirm};
use crate::panes::Direction;
use editor::view_id;

/// The palette that searches files and actions (⌘/Ctrl+K or P).
#[derive(Default)]
pub(crate) struct Palette {
    pub open: bool,
    /// Focus the input on the next frame.
    pub focus: bool,
    pub query: String,
    /// The highlighted result.
    pub index: usize,
}

/// A small dialog with one text field.
#[derive(Default)]
pub(crate) struct LineDialog {
    /// Request focus once the dialog has finished its initial sizing pass.
    pub focus: bool,
    pub open: bool,
    pub text: String,
}

impl LineDialog {
    pub fn with_text(text: &str) -> Self {
        Self {
            open: false,
            focus: false,
            text: text.to_owned(),
        }
    }
}

impl App {
    pub(super) fn dialogs(&mut self, ctx: &Context) {
        self.show_breakpoint_settings(ctx);
        self.search_window(ctx);
        if self.scratch.open {
            let question = Confirm::new(
                "new_scratch",
                t!("shell.scratch.title"),
                t!("shell.scratch.create"),
            );
            let answer = question
                .icon(menu_icons::MenuIcon::Pencil)
                .show_form(ctx, |ui, form| {
                    ui.label(t!("shell.scratch.name"));
                    let field = TextField::new(&mut self.scratch.text);
                    form.line(ui, field.name(t!("shell.scratch.name")));
                });
            match answer {
                Some(Answer::Confirm) => self.create_scratch(),
                Some(_) => self.scratch.open = false,
                None => {}
            }
        }
        self.closing_window(ctx);
    }

    /// Creates the scratch file. The dialog stays open when its name is not accepted.
    fn create_scratch(&mut self) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        match workspace.project.create_scratch(self.scratch.text.trim()) {
            Ok(path) => {
                self.open_tab(&path);
                self.scratch.open = false;
            }
            Err(error) => {
                self.status = t!("shell.scratch.error", error = error).into_owned();
            }
        }
    }

    /// Asks before closing when files are unsaved or background tasks are working.
    pub(super) fn closing_window(&mut self, ctx: &Context) {
        let files = match &self.closing {
            Closing::Files { revisions, .. } => Some(revisions.len()),
            Closing::Asking | Closing::Project(_) => None,
            _ => return,
        };
        let way = match &self.closing {
            Closing::Project(way) => Some(way.clone()),
            _ => None,
        };
        let window = files.is_none() && way.is_none();
        let unsaved_files =
            files.is_some() || window && self.tabs.iter().any(crate::Document::dirty);
        let unsaved_runs = window && self.runs_dirty();
        let unsaved_cells = window && self.tables_dirty();
        let unsaved = unsaved_files || unsaved_runs || unsaved_cells;
        let running = if window { self.tasks.running() } else { 0 };
        let going = if files.is_none() {
            self.going()
        } else {
            Vec::new()
        };
        let plain = window && !unsaved && running == 0 && going.is_empty();
        let title = if way.is_some() {
            t!("leaving.project_title")
        } else if plain {
            t!("shell.closing.confirm_title")
        } else if !going.is_empty() {
            t!("leaving.window_title")
        } else if running > 0 {
            t!("shell.closing.tasks_title")
        } else {
            t!("shell.closing.unsaved_title")
        };
        let label = match (unsaved, running > 0) {
            _ if plain => t!("shell.closing.quit"),
            _ if way.is_some() && going.is_empty() => t!("titlebar.project.close"),
            (true, _) if !going.is_empty() => t!("leaving.discard_and_stop"),
            (false, _) if !going.is_empty() => t!("leaving.stop"),
            (true, true) => t!("shell.closing.discard_and_stop"),
            (false, true) => t!("shell.closing.stop"),
            _ => t!("shell.closing.discard"),
        };
        let mut question =
            Confirm::new("closing_confirm", title, label).cancel(t!("shell.closing.back"));
        if unsaved || running > 0 || !going.is_empty() {
            question = question.danger();
        }
        let answer = question.show(ctx, |ui| {
            if let Some(count) = files {
                ui.label(t!("editor.tab.confirm_close", count = count));
            }
            if unsaved_files && files.is_none() {
                ui.label(t!("shell.closing.unsaved"));
            }
            if unsaved_runs {
                ui.label(t!("shell.closing.unsaved_runs"));
            }
            if unsaved_cells {
                ui.label(t!("shell.closing.unsaved_cells"));
            }
            if plain {
                self.quit_question(ui);
            }
            if running > 0 {
                ui.label(t!("shell.closing.running", running = running));
            }
            if !going.is_empty() {
                ui.label(t!("leaving.names"));
                crate::leaving::show_names(ui, going.iter().map(String::as_str));
            } else if way.is_some() {
                ui.label(t!("leaving.nothing"));
            }
        });
        match answer {
            Some(Answer::Confirm) if files.is_some() => self.confirm_file_close(),
            Some(Answer::Confirm) => match way {
                Some(way) => self.go_way(way, ctx),
                None => self.end_and_close(ctx),
            },
            Some(_) => self.closing = Closing::No,
            None => {}
        }
    }

    /// Asks before quitting when nothing would be lost, and offers not to ask again.
    fn quit_question(&mut self, ui: &mut egui::Ui) {
        ui.label(t!("shell.closing.confirm"));
        ui.add_space(4.0);
        let mut silent = !self.preferences.confirm_quit;
        if ui
            .add(Checkbox::new(&mut silent, t!("shell.closing.dont_ask")))
            .changed()
        {
            self.preferences.confirm_quit = !silent;
            self.save_preferences();
        }
    }

    pub(super) fn shortcuts(&mut self, ctx: &Context) {
        // An open dialog has the keyboard: Escape closes it, not what is behind it.
        if ctx.memory(|memory| memory.top_modal_layer().is_some()) {
            return;
        }
        // Only while a question waits: ⌘/Ctrl+Shift+A selects all in the editor otherwise.
        let question = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        if self.question_waits() && ctx.input_mut(|input| input.consume_key(question, Key::A)) {
            self.show_question(ctx, true);
        }
        // Caret shortcuts in the editor win over the app's: ⌃G on macOS is not go to line,
        // Ctrl+Alt+Shift+J does not toggle the panel and ⌥⌥↑ clones instead of moving lines.
        // The tree comes first when it has the focus; the editor and the global keys follow.
        self.tree_shortcuts(ctx);
        let claimed = self.caret_keys(ctx);
        // Before the global keys: ⌘/Ctrl+K would otherwise also take ⌘/Ctrl+Shift+K.
        if let Some(index) = self
            .active
            .filter(|_| self.editor_shown() && claimed.is_empty())
            && self.line_shortcuts(ctx, index)
        {
            if let Some(view) = self.editor_view_mut() {
                view.carets.collapse();
            }
            self.editor_changed(ctx);
        }
        // The shell owns Ctrl keys and Escape; on macOS the Command shortcuts still work.
        let shell = ctx.memory(|memory| memory.has_focus(egui::Id::unique("neruvik-shell")));
        // ⌘/Ctrl − and = fold code in the editor of a tab; elsewhere they are egui's zoom, which
        // runs at the end of the frame on the keys left over.
        let editor = self.editor_focused(ctx) && self.tool_focused().is_none();
        let bar = crate::bars::has_focus(ctx);
        for (modifiers, key) in shortcut_keys() {
            let mac_command = cfg!(target_os = "macos") && modifiers.command;
            if (shell && !mac_command && key != Key::F10) || claimed.contains(&key) {
                continue;
            }
            if matches!(key, Key::Minus | Key::Plus | Key::Equals) && !editor {
                continue;
            }
            // On a button of a bar Shift+F10 opens its menu; the entry for F10 matches it too.
            if key == Key::F10 && bar && ctx.input(|input| input.modifiers.shift) {
                continue;
            }
            // egui would match them with Shift too, which jumps to the matching bracket.
            if key == Key::Backslash && ctx.input(|input| input.modifiers.shift) {
                continue;
            }
            if ctx.input_mut(|input| input.consume_key(modifiers, key)) {
                self.shortcut(modifiers, key, ctx);
            }
        }
        self.double_shift(ctx);
        let listed = self
            .editor_view()
            .is_some_and(|view| !view.completion.items.is_empty());
        if listed && self.editor_focused(ctx) {
            self.completion_keys(ctx);
        }
        self.code_action_keys(ctx);
    }

    /// Keys of this frame that a caret shortcut takes in the focused editor.
    fn caret_keys(&self, ctx: &Context) -> Vec<Key> {
        if !self.editor_focused(ctx) || !self.editor_shown() {
            return Vec::new();
        }
        let mac = ctx.os() == egui::os::OperatingSystem::Mac;
        let armed = self.editor_view().is_some_and(|view| view.carets.tap.armed);
        ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| crate::carets::claimed_key(event, mac, armed))
                .collect()
        })
    }

    fn shortcut(&mut self, modifiers: egui::Modifiers, key: Key, ctx: &Context) {
        if let Some(number) = digit(key) {
            self.tab_number(number);
            return;
        }
        match key {
            Key::K | Key::P => {
                self.palette.open = !self.palette.open;
                self.palette.focus = self.palette.open;
            }
            Key::S if modifiers.shift => self.open_shelves(),
            Key::S => self.save(ctx),
            Key::Comma => self.open_preferences(preferences::Page::Editor),
            Key::J => {
                self.panels.toggle_bottom();
                self.git.wanted |=
                    self.panels.shows(Dock::History) || self.panels.shows(Dock::Branches);
            }
            Key::Enter
                if ctx.memory(|memory| memory.has_focus(egui::Id::unique("agent-prompt"))) =>
            {
                // While the agent works, the message joins the queue.
                self.send_agent(ctx);
            }
            Key::Enter => {
                if self.editor_focused(ctx) {
                    self.execute_elastic_tab(ctx);
                    self.execute_http_tab(ctx);
                    self.execute_sql_tab(ctx);
                } else {
                    self.elastic_workspace.run_by_keys(ctx);
                }
            }
            Key::F if modifiers.alt => self.request(Operation::Format, ctx, false),
            Key::Period => self.request(Operation::CodeActions, ctx, false),
            Key::Minus | Key::Plus | Key::Equals => {
                let all = modifiers.shift;
                self.fold_command(
                    ctx,
                    match (key == Key::Minus, all) {
                        (true, false) => crate::foldview::Command::Collapse,
                        (true, true) => crate::foldview::Command::CollapseAll,
                        (false, false) => crate::foldview::Command::Expand,
                        (false, true) => crate::foldview::Command::ExpandAll,
                    },
                );
            }
            Key::I => self.open_inline(ctx),
            Key::F if modifiers.shift => {
                if self.search.open {
                    self.search.open = false;
                } else {
                    self.palette.open = false;
                    let selection = self
                        .selected_text(ctx)
                        .filter(|text| !text.contains('\n') && text.trim().len() > 1);
                    self.search.kind = crate::search::Kind::Code;
                    self.open_project_search(ctx, selection);
                }
            }
            Key::F if self.active.is_some() && self.text_to_find_in() => {
                self.find.open = !self.find.open;
                self.focus_editor = !self.find.open;
                if self.find.open {
                    ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("neruvik-find")));
                }
            }
            Key::W | Key::Backslash | Key::F6 => self.pane_shortcut(modifiers, key),
            Key::Tab => self.cycle_tab(if modifiers.shift { -1 } else { 1 }),
            Key::OpenBracket | Key::OpenCurlyBracket if modifiers.shift => self.cycle_tab(-1),
            Key::CloseBracket | Key::CloseCurlyBracket if modifiers.shift => self.cycle_tab(1),
            Key::OpenBracket => self.go_back(true),
            Key::CloseBracket => self.go_back(false),
            Key::L | Key::G => self.open_goto(ctx),
            Key::F2 => self.open_rename(),
            Key::Space => self.request(Operation::Complete, ctx, false),
            Key::F10 if modifiers.shift => self.run_task(ctx),
            Key::F10 if self.debugger.active() => self.debug_step("next"),
            Key::F10 => self.run_task(ctx),
            Key::F11 if modifiers.shift => self.debug_step("stepOut"),
            Key::F11 => self.debug_step("stepIn"),
            Key::F5 if modifiers.shift => {
                if let Some(session) = &mut self.debugger.session {
                    session.stop();
                }
            }
            Key::F5 => self.start_debugging(ctx),
            Key::F9 => {
                if let Some(index) = self.active {
                    let tab = &self.tabs[index];
                    let line = tab.cursor_position().line;
                    let path = tab.relative.clone();
                    self.toggle_breakpoint(&path, line);
                }
            }
            Key::H => self.request(Operation::CallHierarchy, ctx, false),
            Key::B if self.editor_shown() && self.editor_focused(ctx) => {
                self.request(Operation::References, ctx, false);
            }
            Key::F12 if modifiers.shift => self.request(Operation::References, ctx, false),
            Key::F12 => self.request(Operation::Definition, ctx, false),
            // The key is taken before a menu could see it.
            Key::Escape if egui::Popup::is_any_open(ctx) => egui::Popup::close_all(ctx),
            Key::Escape => self.escape(),
            _ => {}
        }
    }

    /// Ends one thing after the other: what is typed in, then a window beside the work.
    fn escape(&mut self) {
        if self.nothing_to_dismiss() && self.close_tool_window() {
            self.focus_editor = true;
            return;
        }
        if let Some(view) = self.editor_view_mut() {
            view.carets.collapse();
        }
        self.palette.open = false;
        self.search.open = false;
        self.scratch.open = false;
        self.goto.open = false;
        self.rename.open = false;
        if self.find.open {
            self.find.open = false;
            self.focus_editor = true;
        }
        if self.inline.open {
            self.inline.close();
            self.focus_editor = true;
        }
        self.reset_suggestions();
    }

    /// Whether Escape has no use for what is typed in now.
    fn nothing_to_dismiss(&self) -> bool {
        let view = self.active.map(|index| &self.tabs[index].view);
        let in_text = view.is_some_and(|view| {
            view.carets.is_multi() || view.hover.is_some() || !view.completion.items.is_empty()
        });
        let typed = self.palette.open || self.search.open || self.scratch.open;
        let asked = self.goto.open || self.rename.open || self.find.open || self.inline.open;
        !in_text && !typed && !asked && self.references.is_none()
    }

    /// Closes one window that stays open beside the work, if there is one.
    fn close_tool_window(&mut self) -> bool {
        if self.git.close_hook_output() || self.views.meaning.take().is_some() {
            return true;
        }
        let windows = [&mut self.views.explain_open, &mut self.shelves_open];
        let open = windows.into_iter().find(|open| **open);
        open.is_some_and(std::mem::take)
    }

    /// Closes the tab in front, splits its pane, or moves the focus to another pane.
    fn pane_shortcut(&mut self, modifiers: egui::Modifiers, key: Key) {
        match key {
            Key::W => self.close_current(),
            Key::F6 => self.step_pane(!modifiers.shift),
            _ if modifiers.alt => self.split_pane(Direction::Down),
            _ => self.split_pane(Direction::Right),
        }
    }

    pub(crate) fn editor_focused(&self, ctx: &Context) -> bool {
        self.active.is_some_and(|index| {
            let id = view_id(
                self.workspace.as_ref().map(Workspace::root),
                &self.tabs[index],
            );
            ctx.memory(|memory| memory.has_focus(id))
        })
    }

    /// Arrows move through the completion list; Tab or Enter inserts the selected one.
    fn completion_keys(&mut self, ctx: &Context) {
        // Enter that writes a doc block belongs to the editor, not to the list.
        let writes_block =
            ctx.input(|input| input.key_pressed(Key::Enter)) && self.enter_writes_block(ctx);
        if writes_block {
            self.clear_completions();
            return;
        }
        let Some(completion) = self.editor_view_mut().map(|view| &mut view.completion) else {
            return;
        };
        let count = completion.items.len();
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
            completion.index = (completion.index + 1) % count;
            completion.scroll_to_selection = true;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
            completion.index = (completion.index + count - 1) % count;
            completion.scroll_to_selection = true;
        }
        if ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, Key::Tab)
                || input.consume_key(egui::Modifiers::NONE, Key::Enter)
        }) {
            let index = completion.index;
            self.insert_completion(index);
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
        (M::SHIFT | M::ALT, Key::F),
        (M::COMMAND, Key::Period),
        (M::COMMAND, Key::B),
        (M::COMMAND, Key::I),
        (command_shift, Key::F),
        (M::COMMAND, Key::F),
        (M::COMMAND, Key::W),
        (M::COMMAND | M::ALT, Key::Backslash),
        (M::COMMAND, Key::Backslash),
        (M::SHIFT, Key::F6),
        (M::NONE, Key::F6),
        (M::CTRL | M::SHIFT, Key::Tab),
        (M::CTRL, Key::Tab),
        (command_shift, Key::OpenBracket),
        (command_shift, Key::CloseBracket),
        (command_shift, Key::OpenCurlyBracket),
        (command_shift, Key::CloseCurlyBracket),
        (M::COMMAND, Key::OpenBracket),
        (M::COMMAND, Key::CloseBracket),
        // With Shift first: ⌘− would otherwise take ⌘⇧− as well.
        (command_shift, Key::Minus),
        (command_shift, Key::Plus),
        (command_shift, Key::Equals),
        (M::COMMAND, Key::Minus),
        (M::COMMAND, Key::Plus),
        (M::COMMAND, Key::Equals),
    ];
    keys.extend(DIGITS.iter().map(|&key| (M::COMMAND, key)));
    keys.extend([
        (M::COMMAND, Key::L),
        (M::CTRL, Key::G),
        (M::NONE, Key::F2),
        (M::CTRL, Key::Space),
        (M::SHIFT, Key::F10),
        (M::NONE, Key::F10),
        (M::SHIFT, Key::F11),
        (M::NONE, Key::F11),
        (M::SHIFT, Key::F5),
        (M::NONE, Key::F5),
        (M::NONE, Key::F9),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_keys_pick_tabs_one_to_nine() {
        assert_eq!(digit(Key::Num1), Some(1));
        assert_eq!(digit(Key::Num5), Some(5));
        assert_eq!(digit(Key::Num9), Some(9));
        assert_eq!(digit(Key::Num0), None);
        assert_eq!(digit(Key::A), None);
    }

    /// The modifiers held when pressing the shortcut `pattern`: ⌘ on macOS, and on
    /// other systems Ctrl, which egui also reports as `command`.
    fn pressed(pattern: egui::Modifiers, mac: bool) -> egui::Modifiers {
        let command = pattern.command || pattern.mac_cmd;
        egui::Modifiers {
            alt: pattern.alt,
            shift: pattern.shift,
            ctrl: pattern.ctrl || (command && !mac),
            mac_cmd: command && mac,
            command: command || (pattern.ctrl && !mac),
        }
    }

    #[test]
    fn no_shortcut_is_taken_by_one_listed_before_it() {
        // `consume_key` matches like `matches_logically`: extra Shift and Alt are ignored,
        // and Ctrl is Command outside macOS. The first match in the list wins, so a
        // shortcut matched by an earlier entry, or listed twice, would never run.
        let keys = shortcut_keys();
        for mac in [false, true] {
            for (index, &(modifiers, key)) in keys.iter().enumerate() {
                let held = pressed(modifiers, mac);
                assert!(
                    held.matches_logically(modifiers),
                    "{modifiers:?} {key:?} does not match itself (mac: {mac})"
                );
                if let Some(&(earlier, _)) = keys[..index]
                    .iter()
                    .find(|&&(pattern, other)| other == key && held.matches_logically(pattern))
                {
                    panic!("{modifiers:?} {key:?} is taken by {earlier:?} (mac: {mac})");
                }
            }
        }
    }
}
