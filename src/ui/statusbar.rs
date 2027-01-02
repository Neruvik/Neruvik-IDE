use crate::chrome::paint_icon;
use crate::theme::text;
use crate::{
    App, Dock, FontId, Path, RichText, Stroke, Ui, bar, language, name, pal, preferences, usage,
};

/// Since when the message in the bar has been there. It goes away after a while, so that an old
/// one is not taken for the state of now.
#[derive(Default)]
pub(crate) struct Age {
    message: String,
    since: f64,
}

/// How long a message stays, in seconds: at least, and more for each character to read.
const STAYS: f64 = 10.0;
const READS: f64 = 0.06;

impl Age {
    /// Whether the message was there long enough. While the pointer is on it, it stays.
    fn passed(&mut self, ui: &Ui, message: &str, hovered: bool) -> bool {
        let now = ui.input(|input| input.time);
        if self.message != message || hovered {
            message.clone_into(&mut self.message);
            self.since = now;
        }
        let stays = STAYS + READS * message.chars().count() as f64;
        let left = stays - (now - self.since);
        if left <= 0.0 {
            self.message.clear();
            return true;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(left));
        false
    }
}

impl App {
    pub(crate) fn statusbar(&mut self, root: &mut Ui) {
        let mut action = None;
        egui::Panel::bottom("status")
            .exact_size(31.0)
            .frame(bar(pal().chrome).inner_margin(egui::Margin::symmetric(8, 0)))
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let atlas = self.icon_atlas.as_ref();
                    let (errors, warnings) = self.problem_counts();
                    if problem_counts(ui, atlas, errors, warnings)
                        .on_hover_text(t!("statusbar.show_problems"))
                        .clicked()
                    {
                        action = Some(StatusAction::Problems);
                    }
                    if !self.status.is_empty() {
                        status_separator(ui);
                        let shown = status_text(ui, &self.status);
                        if self.status_age.passed(ui, &self.status, shown.hovered()) {
                            self.status.clear();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let platform = platform_name();
                        if self.workspace.is_some() {
                            if status_item(ui, atlas, None, platform)
                                .on_hover_text(t!("statusbar.project_settings"))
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
                        self.suggest_item(ui);
                        if let Some(tab) = self.active.map(|index| &self.tabs[index]) {
                            status_separator(ui);
                            let language::Position { line, character } = tab.cursor_position();
                            status_text(ui, &self.language_label(&tab.relative));
                            if tab.editable() {
                                status_text(ui, if tab.format.crlf { "CRLF" } else { "LF" });
                            }
                            let encoding = tab.large.as_ref().map_or_else(
                                || tab.format.encoding.to_string(),
                                |large| large.encoding().map_or_default(|name| name.to_string()),
                            );
                            status_text(ui, &encoding).widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Label, true, &encoding)
                            });
                            status_text(ui, &format!("{}:{}", line + 1, character + 1));
                            if tab.view.carets.is_multi() {
                                status_text(ui, &caret_count(tab.view.carets.len()));
                            }
                            if tab.view.carets.column {
                                status_text(ui, &t!("statusbar.column_mode"));
                            }
                        }
                    });
                });
            });
        match action {
            Some(StatusAction::Problems) => self.panels.show(Dock::Problems),
            Some(StatusAction::Agent) => {
                self.panels.show(crate::tool_windows::Panel::Agent);
                self.agent_activity = true;
            }
            Some(StatusAction::Settings) => self.open_preferences(preferences::Page::Run),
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
        let text = if budget > 0.0 {
            t!(
                "statusbar.agent_budget",
                spent = usage::dollars(today.cost),
                budget = usage::dollars(budget)
            )
        } else {
            t!("statusbar.agent_today", usage = today.label())
        };
        let color = if budget > 0.0 && today.cost >= budget * 0.8 {
            pal().amber
        } else {
            pal().muted
        };
        let response = ui.add(
            egui::Label::new(RichText::new(text).size(text::SMALL).color(color))
                .sense(egui::Sense::click()),
        );
        response
            .on_hover_text(t!(
                "statusbar.agent_tooltip",
                runs = today.runs,
                input = today.input,
                output = today.output
            ))
            .clicked()
    }
}

enum StatusAction {
    Agent,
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
        "" | "txt" => return t!("statusbar.plain_text").into_owned(),
        other => return other.to_uppercase(),
    }
    .into()
}

impl App {
    /// Whether suggestions while typing are on, fetching, or stopped by a failure.
    fn suggest_item(&self, ui: &mut Ui) {
        if !self.preferences.suggestions || self.workspace.is_none() {
            return;
        }
        let (label, hint) = if self.suggest.failed() {
            ("AI ✕", t!("statusbar.suggest.failed"))
        } else if self.suggest.busy() {
            ("AI …", t!("statusbar.suggest.busy"))
        } else {
            ("AI", t!("statusbar.suggest.on"))
        };
        status_item(ui, self.icon_atlas.as_ref(), None, label).on_hover_text(hint);
    }
}

fn status_text(ui: &mut Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::proportional(text::SMALL),
        pal().muted,
    );
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 12.0, 22.0),
        egui::Sense::hover(),
    );
    let y = rect.center().y - galley.size().y / 2.0 - STATUS_TEXT_LIFT;
    ui.painter()
        .galley(egui::pos2(rect.left() + 6.0, y), galley, pal().muted);
    response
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
    let font = FontId::proportional(text::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, pal().muted);
    let inset = if icon.is_some() { 22.0 } else { 6.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + inset + 6.0, 22.0),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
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
    let font = FontId::proportional(text::SMALL);
    let errors = ui
        .painter()
        .layout_no_wrap(errors.to_string(), font.clone(), error_color);
    let warnings = ui
        .painter()
        .layout_no_wrap(warnings.to_string(), font, warning_color);
    let width = 6.0 + 16.0 + errors.size().x + 10.0 + 16.0 + warnings.size().x + 6.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, t!("statusbar.show_problems"))
    });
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

/// "3 cursors" with the plural of the current language.
fn caret_count(count: usize) -> String {
    crate::i18n::plural("statusbar.carets", count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use egui::Context;
    use serde_json::json;

    #[test]
    fn a_message_goes_away_after_a_while() {
        let ctx = Context::default();
        let mut age = Age::default();
        let mut passed = |time: f64, message: &str, hovered: bool| {
            let input = egui::RawInput {
                time: Some(time),
                ..egui::RawInput::default()
            };
            let mut passed = false;
            let _ = ctx.run_ui_quiet(input, |ui| passed = age.passed(ui, message, hovered));
            passed
        };
        assert!(!passed(1.0, "Saved", false));
        assert!(!passed(9.0, "Saved", false));
        assert!(!passed(12.0, "Committed", false), "another one starts anew");
        assert!(!passed(21.0, "Committed", true), "the pointer is on it");
        assert!(!passed(30.0, "Committed", false));
        assert!(passed(32.0, "Committed", false));
        assert!(!passed(33.0, "Committed", false), "the same one again");
    }

    #[test]
    fn language_names_follow_the_mockup() {
        for (path, expected) in [
            ("src/Search.php", "PHP"),
            ("src/main.rs", "Rust"),
            ("web/App.tsx", "TypeScript JSX"),
            ("queries/products.es", "Elasticsearch DSL"),
            ("Makefile", "Makefile"),
            ("notes", "Plain text"),
            ("data.csv", "CSV"),
        ] {
            assert_eq!(language_name(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn caret_counts_take_the_plural() {
        assert_eq!(caret_count(1), "1 cursor");
        assert_eq!(caret_count(2), "2 cursors");
        assert_eq!(caret_count(12), "12 cursors");
    }

    #[test]
    fn problems_are_split_into_errors_and_warnings() {
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        let uri = url::Url::parse("file:///tmp/a.php").unwrap();
        editor.diagnostics.replace(
            uri,
            "server",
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
