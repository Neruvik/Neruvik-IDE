use super::{App, Context, Duration, Instant, Path, PathBuf, fs, tools, workspace};
use serde::{Deserialize, Serialize};

mod exclusions;
mod view;
pub(crate) mod widgets;

pub use view::Page;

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
    pub(crate) agent_in_tab: bool,
    pub(crate) quick_agent: crate::agent::QuickSettings,
    pub navigation_icons_only: bool,
    /// Ask before the window closes, even with nothing unsaved.
    pub confirm_quit: bool,
    /// How many file tabs stay open; past it the tab viewed longest ago closes.
    pub max_tabs: usize,
    /// Show the files of the Git panel as a directory tree instead of a flat list.
    pub git_tree: bool,
    /// How a pull joins the remote's commits: merge, rebase or fast-forward only.
    pub git_pull: crate::git::PullStrategy,
    /// How tall the commit message of the commit view is, in points; what is longer scrolls.
    pub commit_message_height: f32,
    /// Inline or side by side, and the whitespace mode, of the diff tab.
    pub diff: crate::diff_view::Look,
    pub font_size: f32,
    pub(super) line_spacing: LineSpacing,
    pub highlight_current_line: bool,
    pub indent: usize,
    pub line_numbers: bool,
    pub minimap: bool,
    /// Continue long lines on the next row instead of scrolling sideways.
    pub wrap: bool,
    /// How a Markdown file is shown when it is opened to be read.
    pub(crate) markdown_view: crate::preview::View,
    /// Ask the language server to format a file before it is saved.
    pub format_on_save: bool,
    /// Suggest code after the caret while typing, through the Claude CLI.
    pub suggestions: bool,
    pub suggestion_model: crate::suggest::Model,
    pub(super) auto_save: AutoSave,
    pub window: Option<Window>,
    /// Where the panels around the editor are.
    pub(crate) tool_windows: crate::tool_windows::Saved,
    /// The bottom panels go below those at the sides, instead of between them.
    pub(crate) wide_bottom_panel: bool,
    /// The search in the project is a panel, not a window over the editor.
    pub(crate) search_pinned: bool,
    pub language: crate::i18n::Language,
    pub elasticsearch_enabled: bool,
    /// The bundled plugins that are off, by ID. Elasticsearch has a switch of its own.
    pub disabled_plugins: Vec<String>,
    /// The VS Code extension from a file that is on, by ID. One runs at a time.
    pub extension: Option<String>,
    /// The proxy and the history of the HTTP client.
    pub http: crate::http::Settings,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LineSpacing {
    Compact,
    #[default]
    Normal,
    Relaxed,
}

impl LineSpacing {
    fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Compact => t!("prefs.spacing.compact"),
            Self::Normal => t!("prefs.spacing.normal"),
            Self::Relaxed => t!("prefs.spacing.relaxed"),
        }
    }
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

pub const DEFAULT_MAX_TABS: usize = 50;
pub const MAX_TABS: usize = 500;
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
            confirm_quit: true,
            max_tabs: DEFAULT_MAX_TABS,
            git_tree: false,
            git_pull: crate::git::PullStrategy::default(),
            commit_message_height: crate::commit::MESSAGE_HEIGHT,
            diff: crate::diff_view::Look::default(),
            font_size: 14.0,
            line_spacing: LineSpacing::default(),
            highlight_current_line: true,
            indent: 4,
            line_numbers: true,
            minimap: true,
            wrap: false,
            markdown_view: crate::preview::View::default(),
            format_on_save: true,
            suggestions: false,
            suggestion_model: crate::suggest::Model::Haiku,
            auto_save: AutoSave::Off,
            window: None,
            tool_windows: crate::tool_windows::Saved::default(),
            agent_in_tab: false,
            quick_agent: crate::agent::QuickSettings::default(),
            wide_bottom_panel: false,
            search_pinned: false,
            language: crate::i18n::Language::System,
            elasticsearch_enabled: true,
            disabled_plugins: Vec::new(),
            extension: None,
            http: crate::http::Settings::default(),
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
        preferences.max_tabs = preferences.max_tabs.clamp(1, MAX_TABS);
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
        let factor = match self.line_spacing {
            LineSpacing::Compact => 10.0,
            LineSpacing::Normal => 11.0,
            LineSpacing::Relaxed => 13.0,
        };
        (self.font_size * factor / 7.0).round()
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
    ("Mod \\", "prefs.shortcut.split_right"),
    ("Mod Alt \\", "prefs.shortcut.split_down"),
    ("F6, Shift F6", "prefs.shortcut.next_pane"),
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
    ("Mod Shift A", "prefs.shortcut.agent_question"),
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
                // Some platforms report no inner rectangle; the drawable area is the same size.
                viewport.inner_rect.or_else(|| Some(input.content_rect())),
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
        self.preferences_search.clear();
        self.show_tool(tools::Tool::Settings);
    }
}

fn matches_search(query: &str, label: &str) -> bool {
    let label = label.to_lowercase();
    query.split_whitespace().all(|word| label.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_localized_words_in_any_order() {
        assert!(matches_search(
            "wiersz bieżący",
            "Podświetlaj bieżący wiersz"
        ));
        assert!(matches_search("shift f5", "Ctrl Shift F5"));
        assert!(!matches_search("font size", "Font color"));
    }

    #[test]
    fn editor_appearance_survives_reload_and_preserves_legacy_defaults() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("preferences.json");
        fs::write(&path, r#"{"font_size":14}"#)?;
        let mut prefs = Preferences::load(Some(&path));
        assert!(prefs.highlight_current_line);
        assert_eq!(prefs.row_height().to_bits(), 22.0_f32.to_bits());
        prefs.highlight_current_line = false;
        for (spacing, height) in [
            (LineSpacing::Compact, 20.0_f32),
            (LineSpacing::Relaxed, 26.0),
        ] {
            prefs.line_spacing = spacing;
            workspace::write_json(&path, &prefs)?;
            let loaded = Preferences::load(Some(&path));
            assert_eq!(loaded, prefs);
            assert_eq!(loaded.row_height().to_bits(), height.to_bits());
        }
        Ok(())
    }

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
    fn markdown_opens_as_text_until_the_setting_changes() -> serde_json::Result<()> {
        let mut prefs: Preferences = serde_json::from_str(r#"{"wrap":true}"#)?;
        assert_eq!(prefs.markdown_view, crate::preview::View::Text);
        prefs.markdown_view = crate::preview::View::Rendered;
        let restored: Preferences = serde_json::from_str(&serde_json::to_string(&prefs)?)?;
        assert_eq!(restored, prefs);
        Ok(())
    }

    #[test]
    fn elasticsearch_defaults_to_enabled_and_persists_a_disable() -> serde_json::Result<()> {
        let mut preferences: Preferences = serde_json::from_str("{}")?;
        assert!(preferences.elasticsearch_enabled);
        preferences.elasticsearch_enabled = false;
        let restored: Preferences = serde_json::from_str(&serde_json::to_string(&preferences)?)?;
        assert!(!restored.elasticsearch_enabled);
        Ok(())
    }

    #[test]
    fn disabled_elasticsearch_stays_disabled_on_next_app_start() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("preferences.json");
        {
            let mut app = App::with_preferences_path(&Context::default(), None, Some(path.clone()));
            assert!(app.preferences.elasticsearch_enabled);
            app.preferences.elasticsearch_enabled = false;
            app.save_preferences();
        }
        let reopened = App::with_preferences_path(&Context::default(), None, Some(path));
        assert!(!reopened.preferences.elasticsearch_enabled);
        assert_eq!(
            reopened.elastic_host.status(),
            neruvik_plugin_host::Status::Disabled
        );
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
