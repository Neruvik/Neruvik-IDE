//! The page HTTP of the panel Data: the requests of the open file, the other files with requests,
//! the variables with the secrets among them, and the OAuth tokens.

use super::{Scope, Source, Value, is_http_file, summaries, ui::Vars};
use crate::button::{ActionButton, IconButton};
use crate::empty_state::EmptyState;
use crate::list_row::ListRow;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::section::{Pressed, SectionHeader};
use crate::text_field::TextField;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, Frame, PathBuf, RichText, Ui, chrome::text_cell, language, pal};
use egui::{FontId, Rect, Sense, Stroke, vec2};

/// The room at the right end of a variable for its lock or its ✕.
const MARK: f32 = 24.0;

/// The header of a section of the panel. True while the section is open.
fn section(ui: &mut Ui, folded: &mut bool, header: SectionHeader) -> bool {
    pressed(folded, header.show(ui, !*folded))
}

/// Folds the section whose header was pressed. True while it is open.
fn pressed(folded: &mut bool, pressed: Pressed) -> bool {
    *folded ^= pressed.fold;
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

impl App {
    /// The search, the history, and the menu with what can be added.
    fn http_side_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let field = TextField::search(&mut self.http.search)
                .hint(t!("http.panel.search"))
                .width((ui.available_width() - 64.0).max(60.0));
            ui.add(field);
            let history = IconButton::new(MenuIcon::History, t!("http.history.open"));
            if ui.add(history).clicked() {
                self.open_http_history();
            }
            let add = ui.add(IconButton::new(MenuIcon::Plus, t!("http.panel.add")));
            menu::below(&add).show(|ui| {
                if Item::new(t!("http.panel.new_file")).chosen(ui) {
                    self.create_http_file();
                }
                if Item::new(t!("http.postman.import")).chosen(ui) {
                    self.import_postman_collection();
                }
            });
        });
    }

    /// The tab HTTP of the data.
    pub(crate) fn http_side_panel(&mut self, ui: &mut Ui) {
        self.secret_dialog(&ui.ctx().clone());
        Frame::new()
            .inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top: 8,
                bottom: 0,
            })
            .show(ui, |ui| self.http_side_bar(ui));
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
        let query = self.http.search.trim().to_lowercase();
        let found = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let open = file.as_ref().map(|(relative, ..)| relative.clone());
        let others: Vec<PathBuf> = self.workspace.as_ref().map_or_default(|workspace| {
            workspace
                .files
                .iter()
                .filter(|path| is_http_file(path) && Some(*path) != open.as_ref())
                .filter(|path| found(&path.to_string_lossy()))
                .cloned()
                .collect()
        });
        let mut folded = self.http.folded;
        if let Some((relative, text, cursor)) = &file {
            self.scripts_trust_notice(ui, text);
            let mut goto = None;
            let requests = summaries(text);
            let selected = requests.iter().rposition(|summary| summary.line <= *cursor);
            let name = relative
                .file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned());
            let header = SectionHeader::new(name).count(requests.len());
            if section(ui, &mut folded[0], header) {
                let listed = |summary: &super::Summary| {
                    found(&format!("{} {}", summary.method, summary.name))
                };
                for (index, summary) in requests.iter().enumerate() {
                    if listed(summary) && request_row(ui, summary, selected == Some(index)) {
                        goto = Some(summary.line);
                    }
                }
            }
            if let Some(line) = goto {
                self.open_at(relative, language::Position { line, character: 0 });
            }
        } else if others.is_empty() && query.is_empty() {
            let new = ActionButton::primary(t!("http.panel.new_file")).icon(MenuIcon::Plus);
            let empty = EmptyState::new(MenuIcon::Cloud, t!("http.panel.empty"));
            if empty.action(new).show(ui) {
                self.create_http_file();
            }
            return;
        }
        if !others.is_empty() {
            if file.is_some() {
                separator(ui);
            }
            let header = SectionHeader::new(t!("http.panel.files")).count(others.len());
            if section(ui, &mut folded[3], header) {
                for path in &others {
                    if file_row(ui, path) {
                        self.open_tab(path);
                    }
                }
            }
        }
        let Some((relative, text, _)) = file else {
            self.http.folded = folded;
            return;
        };
        separator(ui);
        self.variables_section(ui, &mut folded[1], (&relative, &text));
        separator(ui);
        let count = self.token_count(&ui.ctx().clone());
        if section(
            ui,
            &mut folded[2],
            SectionHeader::new(t!("http.tokens.title")).count(count),
        ) {
            self.http_tokens_section(ui);
        }
        self.http.folded = folded;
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
        let trust = ActionButton::secondary(t!("http.trust.button"));
        if Message::info(t!("http.trust.notice"))
            .action(trust)
            .show(ui)
        {
            if let Some(workspace) = &mut self.workspace {
                workspace.trust.http_scripts = true;
            }
            self.save_trust();
        }
        ui.add_space(6.0);
    }

    /// The variables that the requests of the file can use, the secrets among them.
    fn variables_section(
        &mut self,
        ui: &mut Ui,
        folded: &mut bool,
        (relative, text): (&std::path::Path, &str),
    ) {
        let eye = IconButton::new(MenuIcon::Eye, t!("http.vars.reveal"));
        let environment = self
            .http
            .choice(relative)
            .name()
            .unwrap_or_default()
            .to_owned();
        let header = SectionHeader::new(t!("http.panel.variables"))
            .note(environment)
            .tool(eye.selected(self.http.reveal))
            .tool(IconButton::new(MenuIcon::Plus, t!("http.secret.new")))
            .show(ui, !*folded);
        match header.tool {
            Some(0) => self.http.reveal = !self.http.reveal,
            Some(_) => {
                let choice = self.http.choice(relative);
                self.http.secret_form = Some(super::secret_form::Form::new(choice.name()));
            }
            None => {}
        }
        if pressed(folded, header) {
            self.variables_rows(ui, relative, text);
        }
    }

    fn variables_rows(&mut self, ui: &mut Ui, relative: &std::path::Path, text: &str) {
        let choice = self.http.choice(relative);
        let loaded = self.http_environment_at(relative, choice.name());
        let mut all = Scope::new(text, &self.http.captured, &loaded.environment).all();
        // The settings of the OAuth entries are not variables a request refers to.
        all.retain(|name, _| !name.starts_with("Security."));
        let captured = self.http.captured.clone();
        let reveal = self.http.reveal;
        let mut action = None;
        if all.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(t!("http.vars.empty"))
                    .size(text::SMALL)
                    .color(pal().muted),
            );
        }
        let font = FontId::proportional(text::SMALL);
        let longest = all
            .keys()
            .map(|name| text_width(ui, name, font.clone()))
            .fold(0.0, f32::max);
        for (name, value) in &all {
            let held = captured.contains_key(name);
            action = variable_row(ui, (name, value), (longest, reveal, held)).or(action);
        }
        if !captured.is_empty() {
            ui.add_space(4.0);
            let width = ui.available_width();
            if ui
                .add(
                    ActionButton::secondary(t!("http.vars.clear"))
                        .toolbar()
                        .min_width(width),
                )
                .clicked()
            {
                action = Some(Vars::ClearAll);
            }
        }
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
    let (rect, response) = ListRow::new().show(ui, name);
    let left = rect.left() + 10.0;
    let names = name_width(longest, rect.width());
    let font = FontId::proportional(text::SMALL);
    text_cell(ui, rect, (left, names), (name, font, pal().ink));
    let values = left + names + 12.0;
    let room = rect.right() - MARK - values;
    let mono = FontId::monospace(text::CAPTION);
    // A value can hold line breaks, and a row is one line.
    let line = shown.lines().next().unwrap_or_default();
    text_cell(ui, rect, (values, room), (line, mono, pal().muted));
    let at = egui::pos2(rect.right() - 12.0, rect.center().y);
    let mark = |ui: &Ui, text: &str| {
        let font = FontId::proportional(text::CAPTION);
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
    menu::context(&response).show(|ui| {
        if secret {
            if Item::new(t!("http.secret.forget")).chosen(ui) {
                action = Some(Vars::Forget(name.to_owned()));
            }
        } else if Item::new(t!("http.secret.make")).chosen(ui) {
            action = Some(Vars::Make(name.to_owned(), value.text.clone()));
        }
    });
    response.on_hover_text(format!("{name}\n{shown}\n\n{}", value.source.label()));
    action
}

/// Another `.http` file of the project; whether it was clicked.
fn file_row(ui: &mut Ui, path: &std::path::Path) -> bool {
    let shown = path.to_string_lossy();
    let (rect, response) = ListRow::new().show(ui, &format!("Open file: {shown}"));
    let font = FontId::proportional(text::SMALL);
    let place = (rect.left() + 10.0, rect.width() - 16.0);
    text_cell(ui, rect, place, (&shown, font, pal().ink));
    response.on_hover_text(shown.as_ref()).clicked()
}

/// One request of the list; whether it was clicked.
fn request_row(ui: &mut Ui, summary: &super::Summary, selected: bool) -> bool {
    let row = ListRow::new().selected(selected);
    let said = format!("{} {}", summary.method, summary.name);
    let (rect, response) = row.show(ui, &said);
    let painter = ui.painter();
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
        FontId::proportional(text::CAPTION),
        method_color(&summary.method),
    );
    let font = FontId::proportional(text::SMALL);
    let place = (rect.left() + 76.0, rect.width() - 82.0);
    let elided = text_cell(ui, rect, place, (&summary.name, font, row.ink()));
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
