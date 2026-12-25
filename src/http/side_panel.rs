//! The HTTP panel on the right, in the place of the agent: the requests of the open file, its
//! variables, the secrets and the OAuth tokens.

use super::{Scope, Source, Value, is_http_file, summaries, ui::Vars};
use crate::{App, Color32, Frame, PathBuf, RichText, Ui, language, pal};
use egui::{FontId, Rect, Response, Sense, Stroke, vec2};

/// The height of the buttons at the head and the foot of the panel.
const BUTTON: f32 = 26.0;

/// The room at the right end of a variable for its lock or its ✕.
const MARK: f32 = 24.0;

/// What the buttons at the foot of the panel do.
#[derive(Clone, Copy)]
enum Footer {
    NewFile,
    Import,
}

/// A section's header: the arrow, the title and something muted on the right. Returns
/// whether the section is open.
pub(super) fn section_header(ui: &mut Ui, folded: &mut bool, title: &str, right: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    if response.clicked() {
        *folded = !*folded;
    }
    let painter = ui.painter();
    let arrow = if *folded { "▸" } else { "▾" };
    painter.text(
        egui::pos2(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        arrow,
        FontId::proportional(10.0),
        pal().muted,
    );
    let shown = painter.text(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(11.0),
        pal().muted,
    );
    let room = rect.right() - 6.0 - shown.right() - 8.0;
    let right_text = cut(ui, right, room, FontId::proportional(11.0), pal().muted);
    let at = egui::Align2::RIGHT_CENTER.anchor_size(
        egui::pos2(rect.right() - 6.0, rect.center().y),
        right_text.size(),
    );
    ui.painter().galley(at.min, right_text, pal().muted);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{title} {right}"))
    });
    !*folded
}

fn separator(ui: &mut Ui) {
    ui.add_space(8.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, pal().soft_line),
    );
    ui.add_space(8.0);
}

fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => pal().blue,
        "POST" => pal().green,
        "DELETE" => pal().error,
        "PUT" | "PATCH" => pal().amber,
        _ => pal().purple,
    }
}

/// `text` on one line, ending in `…` when it is wider than `width`.
fn cut(
    ui: &Ui,
    text: &str,
    width: f32,
    font: FontId,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints `text` in the row `rect`, from `left` and at most `width` wide; whether it was cut.
fn cell(ui: &Ui, rect: Rect, (left, width): (f32, f32), text: (&str, FontId, Color32)) -> bool {
    let (text, font, color) = text;
    let galley = cut(ui, text, width, font, color);
    let elided = galley.elided;
    let at = egui::pos2(left, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    elided
}

/// How wide the names of the variables are in a row this wide: as wide as the longest one, but
/// the values keep about half of the row.
fn name_width(longest: f32, row: f32) -> f32 {
    longest.min((row - 10.0 - MARK) * 0.5).max(0.0)
}

fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x
}

/// A button this wide; its text ends in `…` when it does not fit.
fn wide_button(ui: &mut Ui, text: &str, width: f32) -> Response {
    let button = crate::theme::compact(RichText::new(text).size(12.0)).truncate();
    ui.add_sized([width, BUTTON], button)
}

/// The buttons at the foot of the panel: side by side, or one under the other when their texts
/// need more room than that.
fn footer_buttons(ui: &mut Ui) -> Option<Footer> {
    const GAP: f32 = 6.0;
    let mut clicked = None;
    let items = [
        (t!("http.panel.new_file"), Footer::NewFile),
        (t!("http.postman.import"), Footer::Import),
    ];
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
    let half = (ui.available_width() - GAP) / 2.0;
    let padding = 2.0 * ui.spacing().button_padding.x + 2.0;
    let beside = items
        .iter()
        .all(|(text, _)| text_width(ui, text, FontId::proportional(12.0)) + padding <= half);
    if beside {
        ui.horizontal(|ui| {
            for (text, action) in items {
                if wide_button(ui, &text, half).clicked() {
                    clicked = Some(action);
                }
            }
        });
    } else {
        for (text, action) in items {
            if wide_button(ui, &text, ui.available_width()).clicked() {
                clicked = Some(action);
            }
        }
    }
    clicked
}

impl App {
    /// The HTTP panel.
    pub(crate) fn http_side_panel(&mut self, ui: &mut Ui) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, pal().side);
        ui.spacing_mut().item_spacing.y = 0.0;
        Frame::new()
            .inner_margin(egui::Margin {
                left: 16,
                right: 8,
                top: 5,
                bottom: 5,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("HTTP").size(14.0).strong().color(pal().ink));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let panel = crate::tool_windows::Panel::Http;
                        self.panel_buttons(ui, panel, &t!("sidebar.hide"));
                    });
                });
            });
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            line.x_range(),
            line.center().y,
            Stroke::new(1.0_f32, pal().soft_line),
        );
        let history = Frame::new()
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 8,
                bottom: 0,
            })
            .show(ui, |ui| {
                let width = ui.available_width();
                wide_button(ui, &t!("http.history.open"), width).clicked()
            })
            .inner;
        if history {
            self.open_http_history();
        }
        let footer = egui::Panel::bottom("http-side-footer")
            .resizable(false)
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
            .show(ui, footer_buttons)
            .inner;
        match footer {
            Some(Footer::NewFile) => self.create_http_file(),
            Some(Footer::Import) => self.import_postman_collection(),
            None => {}
        }
        egui::ScrollArea::vertical()
            .id_salt("http-side-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(egui::Margin {
                        left: 8,
                        right: 8,
                        top: 8,
                        bottom: 12,
                    })
                    .show(ui, |ui| self.http_side_sections(ui));
            });
    }

    fn http_side_sections(&mut self, ui: &mut Ui) {
        let file = self
            .active
            .and_then(|index| self.tabs.get(index))
            .filter(|tab| is_http_file(&tab.relative))
            .map(|tab| {
                (
                    tab.relative.clone(),
                    tab.text.clone(),
                    tab.cursor_position().line,
                )
            });
        let Some((relative, text, cursor)) = file else {
            ui.add_space(6.0);
            ui.label(
                RichText::new(t!("http.panel.empty"))
                    .size(12.0)
                    .color(pal().muted),
            );
            return;
        };
        self.scripts_trust_notice(ui, &text);
        let mut folded = self.http.folded;
        let mut goto = None;
        let mut open_file = None;
        let requests = summaries(&text);
        let selected = requests.iter().rposition(|summary| summary.line <= cursor);
        if section_header(
            ui,
            &mut folded[0],
            &t!("http.panel.requests"),
            &requests.len().to_string(),
        ) {
            for (index, summary) in requests.iter().enumerate() {
                if request_row(ui, summary, selected == Some(index)) {
                    goto = Some(summary.line);
                }
            }
        }
        let others: Vec<PathBuf> = self.workspace.as_ref().map_or_default(|workspace| {
            workspace
                .files
                .iter()
                .filter(|path| is_http_file(path) && **path != relative)
                .cloned()
                .collect()
        });
        if !others.is_empty() {
            separator(ui);
            if section_header(
                ui,
                &mut folded[4],
                &t!("http.panel.files"),
                &others.len().to_string(),
            ) {
                for path in &others {
                    if file_row(ui, path) {
                        open_file = Some(path.clone());
                    }
                }
            }
        }
        separator(ui);
        let name = relative
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned());
        if section_header(ui, &mut folded[1], &t!("http.panel.variables"), &name) {
            self.variables_rows(ui, &relative, &text);
        }
        separator(ui);
        if section_header(ui, &mut folded[2], &t!("http.panel.secrets"), "") {
            self.secrets_form(ui, &relative);
        }
        separator(ui);
        let count = self.token_count(&ui.ctx().clone());
        if section_header(
            ui,
            &mut folded[3],
            &t!("http.tokens.title"),
            &count.to_string(),
        ) {
            self.http_tokens_section(ui);
        }
        self.http.folded = folded;
        if let Some(path) = open_file {
            self.open_tab(&path);
        }
        if let Some(line) = goto {
            self.open_at(&relative, language::Position { line, character: 0 });
        }
    }

    /// Scripts run code from the project, so they stay off until the project is trusted.
    fn scripts_trust_notice(&mut self, ui: &mut Ui, text: &str) {
        let trusted = self
            .workspace
            .as_ref()
            .is_none_or(|workspace| workspace.trust.http_scripts);
        if trusted || !(text.contains("{%") || text.contains("> ") || text.contains("< ")) {
            return;
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(t!("http.trust.notice"))
                .size(12.0)
                .color(pal().muted),
        );
        ui.add_space(4.0);
        if ui.button(t!("http.trust.button")).clicked() {
            if let Some(workspace) = &mut self.workspace {
                workspace.trust.http_scripts = true;
            }
            self.save_trust();
        }
        ui.add_space(6.0);
    }

    fn variables_rows(&mut self, ui: &mut Ui, relative: &std::path::Path, text: &str) {
        let choice = self.http.choice(relative);
        let loaded = self.http_environment_at(relative, choice.name());
        let mut all = Scope::new(text, &self.http.captured, &loaded.environment).all();
        // The settings of the OAuth entries are not variables a request refers to.
        all.retain(|name, _| !name.starts_with("Security."));
        let captured = self.http.captured.clone();
        let mut reveal = self.http.reveal;
        let mut action = None;
        if all.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(t!("http.vars.empty"))
                    .size(12.0)
                    .color(pal().muted),
            );
        }
        let font = FontId::proportional(12.0);
        let longest = all
            .keys()
            .map(|name| text_width(ui, name, font.clone()))
            .fold(0.0, f32::max);
        for (name, value) in &all {
            let held = captured.contains_key(name);
            action = variable_row(ui, (name, value), (longest, reveal, held)).or(action);
        }
        ui.add_space(6.0);
        ui.checkbox(
            &mut reveal,
            RichText::new(t!("http.vars.reveal")).size(12.0),
        );
        if !captured.is_empty() {
            ui.add_space(4.0);
            let width = ui.available_width();
            if wide_button(ui, &t!("http.vars.clear"), width).clicked() {
                action = Some(Vars::ClearAll);
            }
        }
        self.http.reveal = reveal;
        self.apply_vars(action, choice.name());
    }

    fn secrets_form(&mut self, ui: &mut Ui, relative: &std::path::Path) {
        let choice = self.http.choice(relative);
        let mut draft = self.http.secret_draft.clone();
        ui.add_space(6.0);
        ui.add(
            crate::theme::input(&mut draft.0)
                .hint_text(t!("http.secret.name"))
                .desired_width(ui.available_width()),
        );
        ui.add_space(6.0);
        ui.add(
            crate::theme::input(&mut draft.1)
                .password(true)
                .hint_text(t!("http.secret.value"))
                .desired_width(ui.available_width()),
        );
        ui.add_space(8.0);
        let save = egui::Button::new(RichText::new(t!("http.secret.save_keychain")).strong())
            .corner_radius(7)
            .min_size(vec2(ui.available_width(), 28.0));
        let mut action = None;
        if ui.add(crate::theme::primary(save)).clicked() {
            action = Some(Vars::Save(draft.0.clone(), draft.1.clone()));
        }
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(t!("http.secret.help"))
                    .size(11.0)
                    .color(pal().muted),
            )
            .wrap(),
        );
        self.http.secret_draft = draft;
        self.apply_vars(action, choice.name());
    }
}

/// One variable: its name, its value, or dots for a private one, and what can be done with it.
/// `longest` is the width of the longest name of the list, `held` whether a response gave the
/// value.
fn variable_row(
    ui: &mut Ui,
    (name, value): (&str, &Value),
    (longest, reveal, held): (f32, bool, bool),
) -> Option<Vars> {
    let secret = value.source == Source::Secret;
    let hidden = secret || (value.source.is_private() && !reveal);
    let shown = if hidden {
        "••••••"
    } else {
        &value.text
    };
    let mut action = None;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    let left = rect.left() + 10.0;
    let names = name_width(longest, rect.width());
    let font = FontId::proportional(12.0);
    cell(ui, rect, (left, names), (name, font, pal().ink));
    let values = left + names + 12.0;
    let room = rect.right() - MARK - values;
    let mono = FontId::monospace(11.0);
    // A value can hold line breaks, and a row is one line.
    let line = shown.lines().next().unwrap_or_default();
    cell(ui, rect, (values, room), (line, mono, pal().muted));
    let at = egui::pos2(rect.right() - 12.0, rect.center().y);
    let mark = |ui: &Ui, text: &str| {
        let font = FontId::proportional(10.0);
        ui.painter()
            .text(at, egui::Align2::CENTER_CENTER, text, font, pal().muted);
    };
    if secret {
        mark(ui, "🔒");
    } else if held {
        let clear = Rect::from_center_size(at, vec2(16.0, 16.0));
        let hit = ui.interact(clear, ui.scope_id().with(("clear", name)), Sense::click());
        mark(ui, "✕");
        if hit.clicked() {
            action = Some(Vars::Clear(name.to_owned()));
        }
    } else if response.hovered() {
        // The context menu has this too; the button is for whoever does not look there.
        let lock = Rect::from_center_size(at, vec2(18.0, 18.0));
        let hit = ui.interact(lock, ui.scope_id().with(("lock", name)), Sense::click());
        mark(ui, "🔒");
        if hit.on_hover_text(t!("http.secret.make")).clicked() {
            action = Some(Vars::Make(name.to_owned(), value.text.clone()));
        }
    }
    response.context_menu(|ui| {
        if secret {
            if ui.button(t!("http.secret.forget")).clicked() {
                action = Some(Vars::Forget(name.to_owned()));
                ui.close();
            }
        } else if ui.button(t!("http.secret.make")).clicked() {
            action = Some(Vars::Make(name.to_owned(), value.text.clone()));
            ui.close();
        }
    });
    response.on_hover_text(format!("{name}\n{shown}\n\n{}", value.source.label()));
    action
}

/// Another `.http` file of the project; whether it was clicked.
fn file_row(ui: &mut Ui, path: &std::path::Path) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, pal().hover);
    }
    let shown = path.to_string_lossy();
    let font = FontId::proportional(12.0);
    let place = (rect.left() + 10.0, rect.width() - 16.0);
    cell(ui, rect, place, (&shown, font, pal().ink));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Open file: {shown}"))
    });
    response.on_hover_text(shown.as_ref()).clicked()
}

/// One request of the list; whether it was clicked.
fn request_row(ui: &mut Ui, summary: &super::Summary, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 5.0, pal().active);
    } else if response.hovered() {
        painter.rect_filled(rect, 5.0, pal().hover);
    }
    // The word is too long for the column, and the history and the results say `WS` too.
    let method = if summary.method == super::syntax::WEBSOCKET {
        "WS"
    } else {
        &summary.method
    };
    painter.text(
        egui::pos2(rect.left() + 26.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        method,
        FontId::proportional(10.0),
        method_color(&summary.method),
    );
    let color = if selected { pal().accent } else { pal().ink };
    let font = FontId::proportional(12.0);
    let place = (rect.left() + 76.0, rect.width() - 82.0);
    let elided = cell(ui, rect, place, (&summary.name, font, color));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{} {}", summary.method, summary.name),
        )
    });
    if elided {
        response.on_hover_text(&summary.name).clicked()
    } else {
        response.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RunUiQuiet as _, http::stream_tests::app_in};
    use std::{fs, io};

    /// The texts the panel paints when it is this wide, with the ends of each.
    fn painted(app: &mut App, ctx: &egui::Context, width: f32) -> Vec<(String, f32, f32)> {
        let mut texts = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 900.0))),
                ..egui::RawInput::default()
            };
            let output = ctx.run_ui_quiet(input, |ui| app.http_side_panel(ui));
            texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => {
                        let rows = text.galley.rows.iter().map(|row| row.text());
                        let left = text.pos.x;
                        Some((rows.collect(), left, left + text.galley.size().x))
                    }
                    _ => None,
                })
                .collect();
        }
        texts
    }

    #[test]
    fn a_wider_panel_shows_more_of_names_and_values_and_they_never_overlap() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let request = "A request with a name much longer than twenty letters";
        let value = "https://files.example.org/a/rather/long/path";
        fs::write(
            dir.path().join("api.http"),
            format!(
                "@MESSENGER_TRANSPORT_DSN = {value}\n@id = 7\n\n### {request}\nGET http://a.test\n"
            ),
        )?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        for width in [200.0, 244.0, 400.0, 900.0] {
            let texts = painted(&mut app, &ctx, width);
            let name = texts
                .iter()
                .find(|(text, ..)| text.starts_with("MESS"))
                .expect("the variable");
            let shown = texts
                .iter()
                .find(|(text, ..)| text.starts_with("htt"))
                .expect("its value");
            assert!(name.2 < shown.1, "{width}: {name:?} {shown:?}");
            assert!(shown.2 <= width, "{width}: {shown:?}");
            let whole = |wanted: &str| texts.iter().any(|(text, ..)| text == wanted);
            assert_eq!(whole(request), width >= 400.0, "{width}: {texts:?}");
            assert_eq!(whole(value), width > 500.0, "{width}: {texts:?}");
        }
        Ok(())
    }
}
