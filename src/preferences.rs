use super::{
    App, Context, Duration, FontId, Frame, Instant, Path, PathBuf, RichText, Stroke, Ui, caption,
    fs, pal, theme, tools, welcome, workspace,
};
use serde::{Deserialize, Serialize};

const FONT_SIZES: std::ops::RangeInclusive<f32> = 12.0..=18.0;
const INDENTS: [usize; 3] = [2, 4, 8];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches stored as the settings file's booleans"
)]
pub struct Preferences {
    pub theme: String,
    pub(super) terminal_shell: crate::pty::ShellChoice,
    pub navigation_icons_only: bool,
    pub font_size: f32,
    pub indent: usize,
    pub line_numbers: bool,
    pub minimap: bool,
    /// Continue long lines on the next row instead of scrolling sideways.
    pub wrap: bool,
    /// Ask the language server to format a file before it is saved.
    pub format_on_save: bool,
    /// Suggest code after the caret while typing, through the Claude CLI.
    pub suggestions: bool,
    pub suggestion_model: crate::suggest::Model,
    pub(super) auto_save: AutoSave,
    pub window: Option<Window>,
    pub language: crate::i18n::Language,
}

/// When a dirty editor is saved automatically.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AutoSave {
    #[default]
    Off,
    OnFocusLoss,
    AfterDelay,
}

impl AutoSave {
    fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Off => t!("prefs.auto_save.off"),
            Self::OnFocusLoss => t!("prefs.auto_save.focus_loss"),
            Self::AfterDelay => t!("prefs.auto_save.delay"),
        }
    }
}

pub const DEFAULT_WINDOW: [f32; 2] = [1600.0, 960.0];
pub const MIN_WINDOW: [f32; 2] = [900.0, 580.0];
const WINDOW_SAVE_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: "material".into(),
            terminal_shell: crate::pty::ShellChoice::default(),
            navigation_icons_only: false,
            font_size: 14.0,
            indent: 4,
            line_numbers: true,
            minimap: true,
            wrap: false,
            format_on_save: true,
            suggestions: false,
            suggestion_model: crate::suggest::Model::Haiku,
            auto_save: AutoSave::Off,
            window: None,
            language: crate::i18n::Language::System,
        }
    }
}

impl Preferences {
    pub fn load(path: Option<&Path>) -> Self {
        let mut preferences: Self = path
            .and_then(|path| workspace::read_json(path).ok())
            .unwrap_or_default();
        preferences.font_size = preferences
            .font_size
            .round()
            .clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        if !INDENTS.contains(&preferences.indent) {
            preferences.indent = 4;
        }
        if let Some(window) = &mut preferences.window {
            if window.width.is_finite() && window.height.is_finite() {
                window.width = window.width.clamp(MIN_WINDOW[0], 8000.0);
                window.height = window.height.clamp(MIN_WINDOW[1], 8000.0);
            } else {
                preferences.window = None;
            }
        }
        preferences
    }

    pub fn window_size(&self) -> [f32; 2] {
        self.window
            .map_or(DEFAULT_WINDOW, |window| [window.width, window.height])
    }

    pub fn row_height(&self) -> f32 {
        (self.font_size * 11.0 / 7.0).round()
    }
}

pub fn path() -> Option<PathBuf> {
    workspace::recent_path().map(|recent| recent.with_file_name("preferences.json"))
}

pub fn uses_tabs(text: &str) -> bool {
    let (tabs, spaces) = text.lines().fold((0, 0), |(tabs, spaces), line| {
        match line.as_bytes().first() {
            Some(b'\t') => (tabs + 1, spaces),
            Some(b' ') => (tabs, spaces + 1),
            _ => (tabs, spaces),
        }
    });
    tabs > spaces
}

pub fn indentation(text: &str, cursor: usize, width: usize, tabs: bool) -> String {
    if tabs {
        return "\t".into();
    }
    let column = text
        .chars()
        .take(cursor)
        .collect::<Vec<_>>()
        .iter()
        .rev()
        .take_while(|c| **c != '\n')
        .count();
    " ".repeat(width - column % width)
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Page {
    Appearance,
    #[default]
    Editor,
    Project,
    Shortcuts,
}

// Mod follows egui's COMMAND modifier. Literal Ctrl remains Control on macOS.
const SHORTCUTS: &[(&str, &str)] = &[
    ("Mod .", "prefs.shortcut.quick_fixes"),
    ("Shift Alt F", "prefs.shortcut.format"),
    ("Mod I", "prefs.shortcut.inline_agent"),
    ("F5", "prefs.shortcut.debug"),
    ("Shift F5", "prefs.shortcut.stop_debug"),
    ("F9", "prefs.shortcut.breakpoint"),
    ("F10", "prefs.shortcut.step_over"),
    ("F10", "prefs.shortcut.run_idle"),
    ("F11", "prefs.shortcut.step_into"),
    ("Shift F11", "prefs.shortcut.step_out"),
    ("Mod − / = / +", "prefs.shortcut.fold"),
    ("Mod Shift − / = / +", "prefs.shortcut.fold_all"),
    ("Enter, Mod Enter", "prefs.shortcut.send"),
    ("Ctrl Alt H", "prefs.shortcut.trace"),
    ("Mod K, Mod P", "prefs.shortcut.palette"),
    ("Shift Shift", "prefs.shortcut.search_everywhere"),
    ("Mod Shift F", "prefs.shortcut.search_project"),
    ("Mod F", "prefs.shortcut.search_file"),
    ("Mod S", "prefs.shortcut.save"),
    ("Mod Shift S", "prefs.shortcut.shelves"),
    ("Mod W", "prefs.shortcut.close_tab"),
    ("Ctrl Tab, Ctrl Shift Tab", "prefs.shortcut.next_tab"),
    (
        "Mod Shift ], Mod Shift [",
        "prefs.shortcut.next_tab_bracket",
    ),
    ("Mod 1…8, Mod 9", "prefs.shortcut.tab_number"),
    ("Mod /", "prefs.shortcut.comment"),
    ("Mod D", "prefs.shortcut.duplicate"),
    ("Alt ↑, Alt ↓", "prefs.shortcut.move_lines"),
    ("Mod Shift K", "prefs.shortcut.delete_lines"),
    ("Mod [, Mod ]", "prefs.shortcut.navigate"),
    ("F2", "prefs.shortcut.rename"),
    ("Mod ,", "prefs.shortcut.settings"),
    ("F12", "prefs.shortcut.definition"),
    ("Mod B, Shift F12", "prefs.shortcut.usages"),
    (
        "prefs.shortcut_keys.ctrl_space",
        "prefs.shortcut.suggestions",
    ),
    ("↑, ↓", "prefs.shortcut.select_suggestion"),
    ("Tab, Enter", "prefs.shortcut.accept_suggestion"),
    ("Enter", "prefs.shortcut.apply_fix"),
    ("Enter", "prefs.shortcut.find_next"),
    ("Shift F10", "prefs.shortcut.run"),
    ("Mod J", "prefs.shortcut.toggle_panel"),
    ("Mod Enter", "prefs.shortcut.execute"),
    (
        "prefs.shortcut_keys.arrows_in_terminal",
        "prefs.shortcut.history",
    ),
    (
        "prefs.shortcut_keys.ctrl_click",
        "prefs.shortcut.usages_click",
    ),
    ("prefs.shortcut_keys.tab_in_editor", "prefs.shortcut.indent"),
    ("Escape", "prefs.shortcut.escape"),
    (
        "prefs.shortcut_keys.add_cursor_click",
        "prefs.shortcut.add_cursor",
    ),
    (
        "prefs.shortcut_keys.add_selection_drag",
        "prefs.shortcut.add_selection",
    ),
    (
        "prefs.shortcut_keys.add_word_double_click",
        "prefs.shortcut.add_word",
    ),
    ("prefs.shortcut_keys.column_drag", "prefs.shortcut.column"),
    (
        "prefs.shortcut_keys.column_add_drag",
        "prefs.shortcut.column_add",
    ),
    ("Alt Shift G", "prefs.shortcut.line_ends"),
    (
        "prefs.shortcut_keys.escape_click",
        "prefs.shortcut.single_cursor",
    ),
    ("Mod A", "prefs.shortcut.select_all"),
    ("Mod C, Mod X, Mod V", "prefs.shortcut.clipboard"),
    ("Mod Z", "prefs.shortcut.undo"),
    ("Mod Shift Z, Mod Y", "prefs.shortcut.redo"),
    ("Mod − / = / +", "prefs.shortcut.zoom"),
    ("Mod 0", "prefs.shortcut.reset_zoom"),
    (
        "Mod Shift \\, Ctrl Shift M",
        "prefs.shortcut.matching_bracket",
    ),
];

/// Bindings that differ by more than the name of a modifier.
fn shortcuts(mac: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    let platform = [
        ("Ctrl G, Mod L", "Mod L", "prefs.shortcut.go_to_line"),
        ("Alt J", "Ctrl G", "prefs.shortcut.next_occurrence"),
        (
            "Alt Shift J",
            "Ctrl Shift G",
            "prefs.shortcut.undo_occurrence",
        ),
        (
            "Ctrl Alt Shift J",
            "Ctrl Mod G",
            "prefs.shortcut.all_occurrences",
        ),
        (
            "Alt Shift Insert",
            "Mod Shift 8",
            "prefs.shortcut.column_mode",
        ),
        (
            "prefs.shortcut_keys.clone_cursor_hold",
            "prefs.shortcut_keys.clone_cursor_mac",
            "prefs.shortcut.clone_cursor",
        ),
    ];
    SHORTCUTS.iter().copied().chain(
        platform
            .into_iter()
            .map(move |(other, apple, action)| (if mac { apple } else { other }, action)),
    )
}

fn shortcut_label(combo: &str, mac: bool) -> String {
    let keys = if combo.starts_with("prefs.") {
        t!(combo)
    } else {
        combo.into()
    };
    if mac {
        keys.replace("Mod ", "Cmd ")
            .replace("Alt ", "Option ")
            .replace("Enter", "Return")
    } else {
        keys.replace("Mod ", "Ctrl ")
    }
}

impl App {
    pub(super) fn save_preferences(&mut self) {
        self.window_changed = None;
        if let Some(path) = &self.preferences_path
            && let Some(error) = path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| workspace::write_json(path, &self.preferences))
                .err()
        {
            self.status = t!("prefs.error", error = error).into_owned();
        }
    }

    pub(super) fn track_window(&mut self, ctx: &Context) {
        let (rect, maximized, minimized) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.inner_rect,
                viewport.maximized.unwrap_or(false),
                viewport.minimized.unwrap_or(false),
            )
        });
        if !minimized {
            let size = self.preferences.window_size();
            let mut next = Window {
                width: size[0],
                height: size[1],
                maximized,
            };
            if let Some(rect) =
                rect.filter(|rect| !maximized && rect.width() >= MIN_WINDOW[0] - 1.0)
            {
                next.width = rect.width().round();
                next.height = rect.height().round();
            }
            if self.preferences.window != Some(next) {
                self.preferences.window = Some(next);
                self.window_changed = Some(Instant::now());
            }
        }
        if let Some(changed) = self.window_changed {
            let waited = changed.elapsed();
            if waited >= WINDOW_SAVE_DELAY {
                self.save_preferences();
            } else {
                ctx.request_repaint_after(WINDOW_SAVE_DELAY.saturating_sub(waited));
            }
        }
    }

    pub(super) fn open_preferences(&mut self, page: Page) {
        self.preferences_open = true;
        self.preferences_page = page;
        self.show_tool(tools::Tool::Settings);
    }

    pub(super) fn preferences_window(&mut self, ctx: &Context) {
        if !self.preferences_open {
            return;
        }
        let mut open = true;
        let before = self.preferences.clone();
        let mut edit_runs = false;
        let mut open_config = false;
        let mut session = false;
        let Some(window) = self.tool_window(tools::Tool::Settings) else {
            return;
        };
        window.show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(140.0);
                    for (page, title) in [
                        (Page::Appearance, t!("prefs.page.appearance")),
                        (Page::Editor, t!("prefs.page.editor")),
                        (Page::Project, t!("prefs.page.project")),
                        (Page::Shortcuts, t!("prefs.page.shortcuts")),
                    ] {
                        if ui
                            .add_sized(
                                [140.0, 30.0],
                                egui::Button::selectable(self.preferences_page == page, title),
                            )
                            .clicked()
                        {
                            self.preferences_page = page;
                        }
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_min_height(360.0);
                    match self.preferences_page {
                        Page::Appearance => self.appearance_page(ui),
                        Page::Editor => self.editor_page(ui),
                        Page::Project => (edit_runs, open_config, session) = self.project_page(ui),
                        Page::Shortcuts => shortcuts_page(ui),
                    }
                });
            });
        });
        if self.preferences.theme != before.theme {
            theme::apply(ctx, &self.preferences.theme);
        }
        if self.preferences.language != before.language {
            crate::i18n::apply(self.preferences.language);
            ctx.request_repaint();
        }
        if self.preferences.suggestions != before.suggestions
            || self.preferences.suggestion_model != before.suggestion_model
        {
            // Turning suggestions on again retries a CLI that failed.
            self.suggest.stop();
        }
        if self.preferences != before {
            for tab in &mut self.tabs {
                tab.highlight = None;
            }
            self.save_preferences();
        }
        if session {
            self.persist_session();
        }
        if edit_runs {
            open = false;
            self.open_run_editor();
        }
        if open_config {
            open = false;
            self.open_tab(Path::new(".neruvik/config.json"));
        }
        self.preferences_open = open;
    }

    fn appearance_page(&mut self, ui: &mut Ui) {
        caption(ui, &t!("prefs.language"));
        egui::ComboBox::from_id_salt("language")
            .selected_text(self.preferences.language.label())
            .show_ui(ui, |ui| {
                for language in crate::i18n::Language::ALL {
                    ui.selectable_value(&mut self.preferences.language, language, language.label());
                }
            });
        ui.label(
            RichText::new(t!("prefs.language.hint"))
                .small()
                .color(pal().muted),
        );
        ui.add_space(16.0);
        ui.checkbox(
            &mut self.preferences.navigation_icons_only,
            t!("prefs.navigation_icons_only"),
        );
        ui.add_space(16.0);
        caption(ui, &t!("prefs.theme"));
        for palette in &theme::PALETTES {
            let selected = self.preferences.theme == palette.id;
            let response = Frame::new()
                .fill(palette.base)
                .corner_radius(8.0)
                .stroke(Stroke::new(
                    if selected { 2.0_f32 } else { 1.0_f32 },
                    if selected {
                        palette.accent
                    } else {
                        palette.line
                    },
                ))
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(palette.title()).strong().color(palette.ink));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for color in [
                                palette.comment,
                                palette.blue,
                                palette.purple,
                                palette.green,
                                palette.amber,
                                palette.accent,
                            ] {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(14.0, 14.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(rect.center(), 6.0, color);
                            }
                        });
                    });
                    ui.label(
                        RichText::new("fn main() { println!(\"Neruvik\"); }")
                            .monospace()
                            .color(palette.muted),
                    );
                })
                .response
                .interact(egui::Sense::click());
            if response.clicked() {
                self.preferences.theme = palette.id.into();
            }
            ui.add_space(8.0);
        }
    }

    fn editor_page(&mut self, ui: &mut Ui) {
        caption(ui, &t!("prefs.editor"));
        egui::Grid::new("editor-preferences")
            .num_columns(2)
            .spacing([18.0, 12.0])
            .show(ui, |ui| {
                ui.label(t!("prefs.font_size"));
                ui.add(
                    egui::Slider::new(&mut self.preferences.font_size, FONT_SIZES)
                        .step_by(1.0)
                        .suffix(" px"),
                );
                ui.end_row();
                ui.label(t!("prefs.indent"));
                ui.horizontal(|ui| {
                    for width in INDENTS {
                        ui.selectable_value(&mut self.preferences.indent, width, width.to_string());
                    }
                    ui.label(RichText::new(t!("prefs.indent.spaces")).color(pal().muted));
                });
                ui.end_row();
                ui.label(t!("prefs.line_numbers"));
                ui.checkbox(&mut self.preferences.line_numbers, "");
                ui.end_row();
                ui.label(t!("prefs.minimap"));
                ui.checkbox(&mut self.preferences.minimap, "");
                ui.end_row();
                ui.label(t!("prefs.wrap"));
                ui.checkbox(&mut self.preferences.wrap, "");
                ui.end_row();
                ui.label(t!("prefs.format_on_save"));
                ui.checkbox(&mut self.preferences.format_on_save, "")
                    .on_hover_text(t!("prefs.format_on_save.tooltip"));
                ui.end_row();
                ui.label(t!("prefs.suggestions"));
                ui.checkbox(&mut self.preferences.suggestions, "")
                    .on_hover_text(t!("prefs.suggestions.tooltip"));
                ui.end_row();
                ui.label(t!("prefs.suggestion_model"));
                ui.add_enabled_ui(self.preferences.suggestions, |ui| {
                    egui::ComboBox::from_id_salt("suggestion-model")
                        .selected_text(self.preferences.suggestion_model.label())
                        .show_ui(ui, |ui| {
                            for model in crate::suggest::Model::ALL {
                                ui.selectable_value(
                                    &mut self.preferences.suggestion_model,
                                    model,
                                    model.label(),
                                );
                            }
                        })
                        .response
                        .on_hover_text(t!("prefs.suggestion_model.tooltip"));
                });
                ui.end_row();
                ui.label(t!("prefs.auto_save"));
                egui::ComboBox::from_id_salt("auto-save")
                    .selected_text(self.preferences.auto_save.label())
                    .show_ui(ui, |ui| {
                        for mode in [AutoSave::Off, AutoSave::OnFocusLoss, AutoSave::AfterDelay] {
                            ui.selectable_value(
                                &mut self.preferences.auto_save,
                                mode,
                                mode.label(),
                            );
                        }
                    });
                ui.end_row();
            });
        ui.add_space(10.0);
        ui.label(
            RichText::new(t!("prefs.tab_note"))
                .small()
                .color(pal().muted),
        );
        ui.add_space(14.0);
        caption(ui, &t!("prefs.preview"));
        let font = FontId::monospace(self.preferences.font_size);
        let row = self.preferences.row_height();
        let indent = " ".repeat(self.preferences.indent);
        Frame::new()
            .fill(pal().base)
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (number, line, color) in [
                    (1, "fn main() {".to_owned(), pal().amber),
                    (2, format!("{indent}println!(\"Neruvik\");"), pal().green),
                    (3, "}".to_owned(), pal().ink),
                ] {
                    ui.horizontal(|ui| {
                        ui.set_height(row);
                        if self.preferences.line_numbers {
                            ui.label(
                                RichText::new(format!("{number:>2}"))
                                    .font(font.clone())
                                    .color(pal().muted),
                            );
                        }
                        ui.label(RichText::new(line).font(font.clone()).color(color));
                    });
                }
            });
        ui.add_space(8.0);
        if ui.button(t!("prefs.reset")).clicked() {
            self.preferences = Preferences::default();
        }
    }

    fn project_page(&mut self, ui: &mut Ui) -> (bool, bool, bool) {
        let Some(workspace) = &self.workspace else {
            ui.label(t!("prefs.project.none"));
            return (false, false, false);
        };
        let mut session = false;
        let mut budget = workspace.settings.agent_budget;
        let mut budget_changed = false;
        caption(ui, &t!("prefs.project"));
        ui.label(
            RichText::new(welcome::display_path(workspace.root()))
                .monospace()
                .color(pal().muted),
        );
        ui.add_space(10.0);
        egui::Grid::new("project-preferences")
            .num_columns(2)
            .spacing([18.0, 12.0])
            .show(ui, |ui| {
                ui.label(t!("prefs.environment"));
                egui::ComboBox::from_id_salt("preferences-environment")
                    .selected_text(&self.environment)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for name in workspace.settings.environment_names() {
                            session |= ui
                                .selectable_value(&mut self.environment, name.clone(), name)
                                .changed();
                        }
                    });
                ui.end_row();
                ui.label(t!("prefs.run_config"));
                let current = workspace.runs.get(self.task).map_or_else(
                    || t!("prefs.run_config.none"),
                    |config| config.name.as_str().into(),
                );
                egui::ComboBox::from_id_salt("preferences-run")
                    .selected_text(&*current)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for (index, config) in workspace.runs.iter().enumerate() {
                            session |= ui
                                .selectable_value(&mut self.task, index, &config.name)
                                .changed();
                        }
                    });
                ui.end_row();
                ui.label(t!("prefs.terminal_shell"));
                let shell = &mut self.preferences.terminal_shell;
                egui::ComboBox::from_id_salt("terminal-shell")
                    .selected_text(shell.label())
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for &choice in crate::pty::ShellChoice::OPTIONS {
                            ui.selectable_value(shell, choice, choice.label());
                        }
                    });
                ui.end_row();
                ui.label(t!("prefs.agent_budget"));
                ui.horizontal(|ui| {
                    let response = ui
                        .add(
                            egui::DragValue::new(&mut budget)
                                .range(0.0..=1000.0)
                                .speed(0.1)
                                .fixed_decimals(2)
                                .suffix(" $"),
                        )
                        .on_hover_text(t!("prefs.agent_budget.tooltip"));
                    budget_changed = response.drag_stopped() || response.lost_focus();
                    ui.label(
                        RichText::new(t!("prefs.agent_today", usage = self.usage_today.label()))
                            .color(pal().muted),
                    );
                });
                ui.end_row();
            });
        ui.add_space(10.0);
        ui.label(
            RichText::new(t!("prefs.http.help"))
                .size(11.5)
                .color(pal().muted),
        );
        ui.add_space(14.0);
        let edit = ui.button(t!("prefs.edit_runs")).clicked();
        ui.add_space(6.0);
        let config = ui
            .button(t!("prefs.open_config"))
            .on_hover_text(t!("prefs.open_config.tooltip"))
            .clicked();
        let current = self
            .workspace
            .as_ref()
            .map_or(0.0, |w| w.settings.agent_budget);
        if budget_changed && (budget - current).abs() > f64::EPSILON {
            self.set_agent_budget(budget);
        }
        (edit, config, session)
    }
}

fn shortcuts_page(ui: &mut Ui) {
    caption(ui, &t!("prefs.shortcuts"));
    egui::ScrollArea::vertical()
        .id_salt("shortcuts")
        .max_height(330.0)
        .show(ui, |ui| {
            egui::Grid::new("shortcuts-grid")
                .num_columns(2)
                .striped(true)
                .spacing([24.0, 8.0])
                .show(ui, |ui| {
                    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
                    for (combo, action) in shortcuts(mac) {
                        let keys = shortcut_label(combo, mac);
                        ui.label(RichText::new(keys).monospace().color(pal().accent));
                        ui.label(t!(action));
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_labels_default_to_visible_and_the_setting_persists() -> serde_json::Result<()> {
        let mut prefs: Preferences = serde_json::from_str("{}")?;
        assert!(!prefs.navigation_icons_only);
        prefs.navigation_icons_only = true;
        let restored: Preferences = serde_json::from_str(&serde_json::to_string(&prefs)?)?;
        assert!(restored.navigation_icons_only);
        Ok(())
    }

    #[test]
    fn shortcut_keys_resolve_in_every_locale() {
        for (combo, action) in shortcuts(false).chain(shortcuts(true)) {
            let keys = [action]
                .into_iter()
                .chain(combo.starts_with("prefs.").then_some(combo));
            for key in keys {
                for locale in ["en", "pl"] {
                    assert_ne!(t!(key, locale = locale), key, "{key} missing in {locale}");
                }
            }
        }
    }

    #[test]
    fn shortcut_labels_follow_the_editor_keymap() {
        let binding = |mac, action: &str| {
            let (combo, _) = shortcuts(mac).find(|(_, key)| *key == action).unwrap();
            shortcut_label(combo, mac)
        };
        assert_eq!(binding(true, "prefs.shortcut.go_to_line"), "Cmd L");
        assert_eq!(binding(true, "prefs.shortcut.next_occurrence"), "Ctrl G");
        assert_eq!(
            binding(false, "prefs.shortcut.go_to_line"),
            "Ctrl G, Ctrl L"
        );
        assert_eq!(binding(false, "prefs.shortcut.next_occurrence"), "Alt J");
        assert_eq!(binding(true, "prefs.shortcut.format"), "Shift Option F");
        assert_eq!(binding(false, "prefs.shortcut.quick_fixes"), "Ctrl .");
        assert_eq!(binding(true, "prefs.shortcut.inline_agent"), "Cmd I");
        assert_eq!(binding(true, "prefs.shortcut.trace"), "Ctrl Option H");
        assert_eq!(binding(false, "prefs.shortcut.step_out"), "Shift F11");
    }

    #[test]
    fn indentation_reaches_the_next_stop_or_keeps_tabs() {
        assert_eq!(indentation("ab", 2, 4, false), "  ");
        assert_eq!(indentation("x\n", 2, 4, false), "    ");
        assert_eq!(indentation("x\nabcd", 6, 2, false), "  ");
        assert_eq!(indentation("zażółć", 6, 8, false), "  ");
        assert_eq!(indentation("a", 1, 4, true), "\t");
    }

    #[test]
    fn tab_indented_files_are_detected() {
        assert!(uses_tabs("all:\n\tcc\n\tld\n"));
        assert!(!uses_tabs("fn x() {\n    a();\n\tb();\n    c();\n}"));
        assert!(!uses_tabs("plain"));
    }

    #[test]
    fn stored_values_are_clamped() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("preferences.json");
        fs::write(&path, r#"{"font_size": 40, "indent": 3, "minimap": false}"#).unwrap();
        let preferences = Preferences::load(Some(&path));
        assert_eq!(preferences.font_size.to_bits(), 18.0_f32.to_bits());
        assert_eq!(preferences.indent, 4);
        assert!(!preferences.minimap);
        assert!(preferences.line_numbers);
        assert_eq!(Preferences::load(None), Preferences::default());
        assert_eq!(
            Preferences::default().window_size().map(f32::to_bits),
            DEFAULT_WINDOW.map(f32::to_bits)
        );
        fs::write(
            &path,
            r#"{"window": {"width": 300, "height": 2000, "maximized": true}}"#,
        )
        .unwrap();
        let window = Preferences::load(Some(&path)).window.unwrap();
        assert_eq!(
            (window.width, window.height, window.maximized),
            (900.0, 2000.0, true)
        );
    }
}
