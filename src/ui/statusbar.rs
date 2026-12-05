use crate::chrome::paint_icon;
use crate::{
    language, name, pal, panel, preferences, usage, App, Context, Dock, FontId, Path, RichText,
    Sidebar, Stroke, Ui,
};

impl App {
    pub(crate) fn statusbar(&mut self, ctx: &Context) {
        let mut action = None;
        egui::TopBottomPanel::bottom("status")
            .exact_height(31.0)
            .frame(panel(pal().chrome).inner_margin(egui::Margin::symmetric(8, 0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let atlas = self.icon_atlas.as_ref();
                    if let Some(workspace) = &self.workspace {
                        let (icon, label, hint) = workspace.branch.as_ref().map_or_else(
                            || (8, name(workspace.root()), "Pokaż projekt"),
                            |branch| (2, branch.clone(), "Otwórz Git"),
                        );
                        if status_item(ui, atlas, Some(icon), &label)
                            .on_hover_text(hint)
                            .clicked()
                        {
                            action = Some(if workspace.branch.is_some() {
                                StatusAction::Git
                            } else {
                                StatusAction::Project
                            });
                        }
                        status_separator(ui);
                    }
                    let (errors, warnings) = self.problem_counts();
                    if problem_counts(ui, atlas, errors, warnings)
                        .on_hover_text("Pokaż problemy")
                        .clicked()
                    {
                        action = Some(StatusAction::Problems);
                    }
                    if !self.status.is_empty() {
                        status_separator(ui);
                        status_text(ui, &self.status);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let platform = platform_name();
                        if self.workspace.is_some() {
                            if status_item(ui, atlas, None, platform)
                                .on_hover_text("Ustawienia projektu")
                                .clicked()
                            {
                                action = Some(StatusAction::Settings);
                            }
                        } else {
                            status_text(ui, platform);
                        }
                        if self.agent_usage_item(ui) {
                            action = Some(StatusAction::Agent);
                        }
                        if let Some(tab) = self.active.map(|index| &self.tabs[index]) {
                            status_separator(ui);
                            let position = language::position(&tab.text, tab.cursor);
                            status_text(ui, &self.language_label(&tab.relative));
                            status_text(ui, if tab.crlf { "CRLF" } else { "LF" });
                            status_text(ui, "UTF-8");
                            status_text(
                                ui,
                                &format!("{}:{}", position.line + 1, position.character + 1),
                            );
                            if self.carets.is_multi() {
                                status_text(ui, &caret_count(self.carets.len()));
                            }
                            if self.carets.column {
                                status_text(ui, "Kolumny");
                            }
                        }
                    });
                });
            });
        match action {
            Some(StatusAction::Git) => {
                self.sidebar = Sidebar::Git;
                self.sidebar_open = true;
                self.git.wanted = true;
            }
            Some(StatusAction::Project) => {
                self.sidebar = Sidebar::Project;
                self.sidebar_open = true;
            }
            Some(StatusAction::Problems) => self.dock = Some(Dock::Problems),
            Some(StatusAction::Agent) => {
                self.agent = true;
                self.agent_activity = true;
            }
            Some(StatusAction::Settings) => self.open_preferences(preferences::Page::Project),
            None => {}
        }
    }

    /// Today's agent cost, amber near the daily limit; true when clicked.
    fn agent_usage_item(&self, ui: &mut Ui) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        let today = &self.usage_today;
        let budget = workspace.settings.agent_budget;
        if today.runs == 0 && budget <= 0.0 {
            return false;
        }
        status_separator(ui);
        let mut text = format!("Agent dziś: {}", today.label());
        if budget > 0.0 {
            text = format!(
                "Agent dziś: {} z {}",
                usage::dollars(today.cost),
                usage::dollars(budget)
            );
        }
        let color = if budget > 0.0 && today.cost >= budget * 0.8 {
            pal().amber
        } else {
            pal().muted
        };
        let response = ui.add(
            egui::Label::new(RichText::new(text).size(12.0).color(color))
                .sense(egui::Sense::click()),
        );
        response
            .on_hover_text(format!(
                "Dzisiaj w tym projekcie: {} uruchomień, {} tokenów wejścia, {} wyjścia. Koszt podaje Claude Code; Codex podaje tylko tokeny.",
                today.runs, today.input, today.output
            ))
            .clicked()
    }

    pub(super) fn problem_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);
        for diagnostic in self.diagnostics.values().flatten() {
            match diagnostic["severity"].as_u64() {
                Some(1) | None => counts.0 += 1,
                Some(2) => counts.1 += 1,
                _ => {}
            }
        }
        counts
    }
}

enum StatusAction {
    Agent,
    Git,
    Project,
    Problems,
    Settings,
}

pub(crate) fn language_name(path: &Path) -> String {
    if name(path) == "Makefile" {
        return "Makefile".into();
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_lowercase();
    match extension.as_str() {
        "php" => "PHP",
        "rs" => "Rust",
        "go" => "Go",
        "py" => "Python",
        "ts" | "mts" | "cts" => "TypeScript",
        "tsx" => "TypeScript JSX",
        "js" | "mjs" | "cjs" => "JavaScript",
        "jsx" => "JavaScript JSX",
        "vue" => "Vue",
        "svelte" => "Svelte",
        "html" | "htm" => "HTML",
        "css" => "CSS",
        "scss" => "SCSS",
        "json" => "JSON",
        "toml" => "TOML",
        "yaml" | "yml" => "YAML",
        "xml" => "XML",
        "md" => "Markdown",
        "sql" => "SQL",
        "http" => "HTTP",
        "es" => "Elasticsearch DSL",
        "sh" | "bash" | "zsh" => "Shell",
        "mk" => "Makefile",
        "" | "txt" => "Tekst",
        other => return other.to_uppercase(),
    }
    .into()
}

fn status_text(ui: &mut Ui, text: &str) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(12.0), pal().muted);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 12.0, 22.0),
        egui::Sense::hover(),
    );
    let y = rect.center().y - galley.size().y / 2.0 - STATUS_TEXT_LIFT;
    ui.painter()
        .galley(egui::pos2(rect.left() + 6.0, y), galley, pal().muted);
}

fn status_separator(ui: &mut Ui) {
    ui.add(
        egui::Separator::default()
            .vertical()
            .spacing(10.0)
            .shrink(8.0),
    );
}

const STATUS_TEXT_LIFT: f32 = 1.0;

fn status_item(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    label: &str,
) -> egui::Response {
    let font = FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, pal().muted);
    let inset = if icon.is_some() { 22.0 } else { 6.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + inset + 6.0, 22.0),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, pal().hover);
    }
    if let Some(icon) = icon {
        paint_icon(
            ui,
            atlas,
            icon,
            egui::pos2(rect.left() + 12.0, rect.center().y),
            13.0,
            pal().muted,
        );
    }
    let y = rect.center().y - galley.size().y / 2.0 - STATUS_TEXT_LIFT;
    ui.painter()
        .galley(egui::pos2(rect.left() + inset, y), galley, pal().muted);
    response
}

fn problem_counts(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    errors: usize,
    warnings: usize,
) -> egui::Response {
    let error_color = if errors > 0 { pal().error } else { pal().muted };
    let warning_color = if warnings > 0 {
        pal().amber
    } else {
        pal().muted
    };
    let font = FontId::proportional(12.0);
    let errors = ui
        .painter()
        .layout_no_wrap(errors.to_string(), font.clone(), error_color);
    let warnings = ui
        .painter()
        .layout_no_wrap(warnings.to_string(), font, warning_color);
    let width = 6.0 + 16.0 + errors.size().x + 10.0 + 16.0 + warnings.size().x + 6.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Problemy"));
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, pal().hover);
    }
    let y = rect.center().y;
    let mut x = rect.left() + 6.0;
    paint_icon(ui, atlas, 6, egui::pos2(x + 6.5, y), 13.0, error_color);
    x += 16.0;
    let text_y = y - errors.size().y / 2.0 - STATUS_TEXT_LIFT;
    let error_width = errors.size().x;
    ui.painter()
        .galley(egui::pos2(x, text_y), errors, error_color);
    x += error_width + 10.0;
    let top = egui::pos2(x + 6.5, y - 5.5);
    let left = egui::pos2(x + 0.5, y + 5.0);
    let right = egui::pos2(x + 12.5, y + 5.0);
    let stroke = Stroke::new(1.3_f32, warning_color);
    ui.painter()
        .add(egui::Shape::closed_line(vec![top, right, left], stroke));
    ui.painter().line_segment(
        [egui::pos2(x + 6.5, y - 1.5), egui::pos2(x + 6.5, y + 1.5)],
        stroke,
    );
    ui.painter()
        .circle_filled(egui::pos2(x + 6.5, y + 3.3), 0.7, warning_color);
    x += 16.0;
    ui.painter()
        .galley(egui::pos2(x, text_y), warnings, warning_color);
    response
}

fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    }
}

/// "3 kursory", "5 kursorów" with the Polish plural.
fn caret_count(count: usize) -> String {
    let few = (2..=4).contains(&(count % 10)) && !(12..=14).contains(&(count % 100));
    format!("{count} {}", if few { "kursory" } else { "kursorów" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn language_names_follow_the_mockup() {
        for (path, expected) in [
            ("src/Search.php", "PHP"),
            ("src/main.rs", "Rust"),
            ("web/App.tsx", "TypeScript JSX"),
            ("queries/products.es", "Elasticsearch DSL"),
            ("Makefile", "Makefile"),
            ("notes", "Tekst"),
            ("data.csv", "CSV"),
        ] {
            assert_eq!(language_name(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn caret_counts_take_the_polish_plural() {
        assert_eq!(caret_count(2), "2 kursory");
        assert_eq!(caret_count(5), "5 kursorów");
        assert_eq!(caret_count(12), "12 kursorów");
        assert_eq!(caret_count(23), "23 kursory");
    }

    #[test]
    fn problems_are_split_into_errors_and_warnings() {
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        let uri = url::Url::parse("file:///tmp/a.php").unwrap();
        editor.diagnostics.insert(
            uri,
            vec![
                json!({"severity": 1}),
                json!({}),
                json!({"severity": 2}),
                json!({"severity": 3}),
                json!({"severity": 4}),
            ],
        );
        assert_eq!(editor.problem_counts(), (2, 1));
    }
}
