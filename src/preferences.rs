use super::{
    caption, fs, pal, theme, tools, welcome, workspace, App, Context, Duration, FontId, Frame,
    Instant, Path, PathBuf, RichText, Stroke, Ui,
};
use serde::{Deserialize, Serialize};

const FONT_SIZES: std::ops::RangeInclusive<f32> = 12.0..=18.0;
const INDENTS: [usize; 3] = [2, 4, 8];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Preferences {
    pub theme: String,
    pub font_size: f32,
    pub indent: usize,
    pub line_numbers: bool,
    pub minimap: bool,
    /// Ask the language server to format a file before it is saved.
    pub format_on_save: bool,
    pub window: Option<Window>,
    pub language: crate::i18n::Language,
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
            font_size: 14.0,
            indent: 4,
            line_numbers: true,
            minimap: true,
            format_on_save: true,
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

const SHORTCUTS: [(&str, &str); 44] = [
    (
        "Enter w polu Agenta",
        "Wyślij wiadomość (Shift+Enter: nowa linia)",
    ),
    ("Ctrl Alt H", "Ślad wykonania (drzewo wywołań)"),
    ("⌘/Ctrl K, ⌘/Ctrl P", "Paleta plików i akcji"),
    ("Shift Shift", "Szukaj wszędzie"),
    ("⌘/Ctrl Shift F", "Szukaj w projekcie"),
    ("⌘/Ctrl F", "Szukaj w pliku"),
    ("⌘/Ctrl S", "Zapisz"),
    ("⌘/Ctrl Shift S", "Półki: odłóż otwarte karty"),
    ("⌘/Ctrl W", "Zamknij kartę"),
    ("Ctrl Tab, Ctrl Shift Tab", "Następna, poprzednia karta"),
    (
        "⌘/Ctrl Shift ], ⌘/Ctrl Shift [",
        "Następna, poprzednia karta",
    ),
    ("⌘/Ctrl 1…8, ⌘/Ctrl 9", "Karta o numerze, ostatnia karta"),
    ("⌘/Ctrl /", "Zakomentuj lub odkomentuj wiersze"),
    ("⌘/Ctrl D", "Powiel wiersze"),
    ("Alt ↑, Alt ↓", "Przesuń wiersze w górę, w dół"),
    ("⌘/Ctrl Shift K", "Usuń wiersze"),
    ("Ctrl G, ⌘/Ctrl L", "Przejdź do wiersza"),
    ("⌘/Ctrl [, ⌘/Ctrl ]", "Wstecz, dalej po miejscach skoków"),
    ("F2", "Zmień nazwę symbolu (LSP)"),
    ("⌘/Ctrl ,", "Ustawienia"),
    ("F12", "Przejdź do definicji"),
    ("Shift F12", "Pokaż użycia"),
    ("Ctrl Spacja", "Podpowiedzi"),
    ("Tab, Enter", "Wstaw podpowiedź"),
    ("Shift F10", "Uruchom konfigurację"),
    ("⌘/Ctrl J", "Pokaż lub ukryj dolny panel"),
    ("⌘/Ctrl Enter", "Wykonaj żądanie .es, .http lub .sql"),
    ("↑ ↓ w terminalu", "Historia poleceń"),
    ("⌘/Ctrl klik", "Pokaż użycia symbolu"),
    ("Tab w edytorze", "Wcięcie spacjami lub tabulatorem"),
    ("Escape", "Zamknij paletę i wyszukiwanie"),
    ("Alt Shift klik · ⌥⇧ klik", "Dodaj lub usuń kursor"),
    (
        "Alt Shift przeciągnij · ⌥⇧ przeciągnij",
        "Dodaj zaznaczenie",
    ),
    ("Alt Shift 2× klik · ⌥⇧ 2× klik", "Dodaj zaznaczenie słowa"),
    ("Alt przeciągnij · ⌥ przeciągnij", "Zaznaczenie kolumnowe"),
    (
        "Ctrl Alt Shift przeciągnij · ⌘⌥⇧ przeciągnij",
        "Dodaj zaznaczenie kolumnowe",
    ),
    (
        "Ctrl Ctrl ↑↓ · ⌥⌥ ↑↓ (przytrzymaj)",
        "Klonuj kursor wyżej, niżej",
    ),
    ("Alt J · ⌃G", "Zaznacz słowo, potem następne wystąpienie"),
    ("Alt Shift J · ⌃⇧G", "Odznacz ostatnie wystąpienie"),
    ("Ctrl Alt Shift J · ⌃⌘G", "Zaznacz wszystkie wystąpienia"),
    (
        "Alt Shift G · ⌥⇧G",
        "Kursory na końcach zaznaczonych wierszy",
    ),
    ("Alt Shift Insert · ⌘⇧8", "Tryb zaznaczania kolumnowego"),
    ("Escape, klik", "Wróć do jednego kursora"),
    ("⌘/Ctrl Z, ⌘/Ctrl Shift Z", "Cofnij, ponów"),
];

impl App {
    pub(super) fn save_preferences(&mut self) {
        self.window_changed = None;
        if let Some(path) = &self.preferences_path {
            if let Some(error) = path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| workspace::write_json(path, &self.preferences))
                .err()
            {
                self.status = format!("Ustawienia: {error}");
            }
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
                        (Page::Appearance, "Wygląd"),
                        (Page::Editor, "Edytor"),
                        (Page::Project, "Projekt"),
                        (Page::Shortcuts, "Skróty"),
                    ] {
                        if ui
                            .add_sized(
                                [140.0, 30.0],
                                egui::SelectableLabel::new(self.preferences_page == page, title),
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
        caption(ui, "MOTYW");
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
                        ui.label(RichText::new(palette.name).strong().color(palette.ink));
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
        caption(ui, "EDYTOR");
        egui::Grid::new("editor-preferences")
            .num_columns(2)
            .spacing([18.0, 12.0])
            .show(ui, |ui| {
                ui.label("Rozmiar czcionki");
                ui.add(
                    egui::Slider::new(&mut self.preferences.font_size, FONT_SIZES)
                        .step_by(1.0)
                        .suffix(" px"),
                );
                ui.end_row();
                ui.label("Wcięcie klawiszem Tab");
                ui.horizontal(|ui| {
                    for width in INDENTS {
                        ui.selectable_value(&mut self.preferences.indent, width, width.to_string());
                    }
                    ui.label(RichText::new("spacje").color(pal().muted));
                });
                ui.end_row();
                ui.label("Numery wierszy");
                ui.checkbox(&mut self.preferences.line_numbers, "");
                ui.end_row();
                ui.label("Minimapa");
                ui.checkbox(&mut self.preferences.minimap, "");
                ui.end_row();
                ui.label("Formatuj przy zapisie");
                ui.checkbox(&mut self.preferences.format_on_save, "")
                    .on_hover_text("Serwer językowy formatuje plik przed zapisem (rustfmt, prettier…); bez serwera plik zapisuje się bez zmian");
                ui.end_row();
            });
        ui.add_space(10.0);
        ui.label(
            RichText::new(
                "W plikach wcinanych tabulatorami, np. Makefile i Go, Tab dalej wstawia tabulator.",
            )
            .small()
            .color(pal().muted),
        );
        ui.add_space(14.0);
        caption(ui, "PODGLĄD");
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
        if ui.button("Przywróć domyślne").clicked() {
            self.preferences = Preferences::default();
        }
    }

    fn project_page(&mut self, ui: &mut Ui) -> (bool, bool, bool) {
        let Some(workspace) = &self.workspace else {
            ui.label("Otwórz projekt, aby zmienić jego ustawienia.");
            return (false, false, false);
        };
        let mut session = false;
        let mut budget = workspace.settings.agent_budget;
        let mut budget_changed = false;
        caption(ui, "PROJEKT");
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
                ui.label("Środowisko");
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
                ui.label("Konfiguracja uruchamiania");
                let current = workspace
                    .runs
                    .get(self.task)
                    .map_or("Brak konfiguracji", |config| config.name.as_str());
                egui::ComboBox::from_id_salt("preferences-run")
                    .selected_text(current)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for (index, config) in workspace.runs.iter().enumerate() {
                            session |= ui
                                .selectable_value(&mut self.task, index, &config.name)
                                .changed();
                        }
                    });
                ui.end_row();
                ui.label("Dzienny limit agenta");
                ui.horizontal(|ui| {
                    let response = ui
                        .add(
                            egui::DragValue::new(&mut budget)
                                .range(0.0..=1000.0)
                                .speed(0.1)
                                .fixed_decimals(2)
                                .suffix(" $"),
                        )
                        .on_hover_text("0 to brak limitu. Po jego przekroczeniu Neruvik nie uruchomi agenta do końca dnia (UTC).");
                    budget_changed = response.drag_stopped() || response.lost_focus();
                    ui.label(
                        RichText::new(format!("dziś: {}", self.usage_today.label()))
                            .color(pal().muted),
                    );
                });
                ui.end_row();
            });
        ui.add_space(14.0);
        let edit = ui.button("Edytuj konfiguracje…").clicked();
        ui.add_space(6.0);
        let config = ui
            .button("Otwórz .neruvik/config.json")
            .on_hover_text("Środowiska, serwery językowe, Elasticsearch i agent")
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
    caption(ui, "SKRÓTY KLAWISZOWE");
    egui::ScrollArea::vertical()
        .id_salt("shortcuts")
        .max_height(330.0)
        .show(ui, |ui| {
            egui::Grid::new("shortcuts-grid")
                .num_columns(2)
                .striped(true)
                .spacing([24.0, 8.0])
                .show(ui, |ui| {
                    for (keys, action) in SHORTCUTS {
                        ui.label(RichText::new(keys).monospace().color(pal().accent));
                        ui.label(action);
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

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
