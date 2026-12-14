//! The HTTP panel on the right, in the place of the agent: the requests of the open file, its
//! variables, the secrets and the OAuth tokens.

use super::{Scope, Source, is_http_file, summaries, ui::Vars};
use crate::{App, Color32, Frame, PathBuf, RichText, Ui, language, pal};
use egui::{FontId, Rect, Sense, Stroke, vec2};

/// The width of the panel, as in the design.
const WIDTH: f32 = 244.0;

/// What the links at the foot of the panel do.
#[derive(Clone, Copy)]
enum Footer {
    NewFile,
    Import,
    History,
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
    painter.text(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(11.0),
        pal().muted,
    );
    painter.text(
        egui::pos2(rect.right() - 6.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        right,
        FontId::proportional(11.0),
        pal().muted,
    );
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

impl App {
    /// The HTTP panel on the right.
    pub(crate) fn http_side_panel(&mut self, root: &mut Ui) {
        egui::Panel::right("http-panel")
            .resizable(false)
            .exact_size(WIDTH)
            .frame(Frame::new().fill(pal().side))
            .show(root, |ui| {
                let edge = ui.max_rect();
                ui.painter().vline(
                    edge.left(),
                    edge.y_range(),
                    Stroke::new(1.0_f32, pal().line),
                );
                ui.spacing_mut().item_spacing.y = 0.0;
                Frame::new()
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 8,
                        top: 12,
                        bottom: 11,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("HTTP").size(14.0).strong().color(pal().ink));
                    });
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().hline(
                    line.x_range(),
                    line.center().y,
                    Stroke::new(1.0_f32, pal().soft_line),
                );
                let mut footer = None;
                egui::Panel::bottom("http-side-footer")
                    .resizable(false)
                    .frame(Frame::new().inner_margin(egui::Margin::symmetric(16, 8)))
                    .show(ui, |ui| {
                        for (key, action) in [
                            ("http.panel.new_file", Footer::NewFile),
                            ("http.postman.import", Footer::Import),
                            ("http.history.open", Footer::History),
                        ] {
                            let link = RichText::new(t!(key)).size(12.0).color(pal().muted);
                            if ui
                                .add(egui::Label::new(link).sense(Sense::click()))
                                .clicked()
                            {
                                footer = Some(action);
                            }
                        }
                    });
                match footer {
                    Some(Footer::NewFile) => self.create_http_file(),
                    Some(Footer::Import) => self.import_postman_collection(),
                    Some(Footer::History) => self.open_http_history(),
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
        for (name, value) in &all {
            let secret = value.source == Source::Secret;
            let hidden = secret || (value.source.is_private() && !reveal);
            let shown = if hidden {
                "••••••".to_owned()
            } else {
                value.text.clone()
            };
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
            let painter = ui.painter();
            painter.text(
                egui::pos2(rect.left() + 10.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                FontId::proportional(12.0),
                pal().ink,
            );
            painter.text(
                egui::pos2(rect.left() + 88.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                trim_to(&shown, 17),
                FontId::monospace(11.0),
                pal().muted,
            );
            let at = egui::pos2(rect.right() - 12.0, rect.center().y);
            if secret {
                painter.text(
                    at,
                    egui::Align2::CENTER_CENTER,
                    "🔒",
                    FontId::proportional(10.0),
                    pal().muted,
                );
            } else if response.hovered() && !captured.contains_key(name) {
                // The context menu has this too; the button is for whoever does not look there.
                let lock = Rect::from_center_size(at, vec2(18.0, 18.0));
                let hit = ui.interact(lock, ui.scope_id().with(("lock", name)), Sense::click());
                ui.painter().text(
                    at,
                    egui::Align2::CENTER_CENTER,
                    "🔒",
                    FontId::proportional(10.0),
                    pal().muted,
                );
                if hit.on_hover_text(t!("http.secret.make")).clicked() {
                    action = Some(Vars::Make(name.clone(), value.text.clone()));
                }
            } else if captured.contains_key(name) {
                let clear = Rect::from_center_size(at, vec2(16.0, 16.0));
                let hit = ui.interact(clear, ui.scope_id().with(("clear", name)), Sense::click());
                ui.painter().text(
                    at,
                    egui::Align2::CENTER_CENTER,
                    "✕",
                    FontId::proportional(10.0),
                    pal().muted,
                );
                if hit.clicked() {
                    action = Some(Vars::Clear(name.clone()));
                }
            }
            response.context_menu(|ui| {
                if secret {
                    if ui.button(t!("http.secret.forget")).clicked() {
                        action = Some(Vars::Forget(name.clone()));
                        ui.close();
                    }
                } else if ui.button(t!("http.secret.make")).clicked() {
                    action = Some(Vars::Make(name.clone(), value.text.clone()));
                    ui.close();
                }
            });
            response.on_hover_text(value.source.label());
        }
        ui.add_space(6.0);
        ui.checkbox(
            &mut reveal,
            RichText::new(t!("http.vars.reveal")).size(12.0),
        );
        if !captured.is_empty() {
            ui.add_space(4.0);
            let clear = RichText::new(t!("http.vars.clear"))
                .size(12.0)
                .color(pal().accent);
            if ui
                .add(egui::Label::new(clear).sense(Sense::click()))
                .clicked()
            {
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

/// `abcdefghijklmnopq…` for a value that does not fit.
fn trim_to(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else {
        format!(
            "{}…",
            text.chars()
                .take(width.saturating_sub(1))
                .collect::<String>()
        )
    }
}

/// Another `.http` file of the project; whether it was clicked.
fn file_row(ui: &mut Ui, path: &std::path::Path) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, pal().hover);
    }
    let shown = path.to_string_lossy();
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        trim_to(&shown, 30),
        FontId::proportional(12.0),
        pal().ink,
    );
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
    let (color, name) = if selected {
        (pal().accent, summary.name.clone())
    } else {
        (pal().ink, summary.name.clone())
    };
    painter.text(
        egui::pos2(rect.left() + 76.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        trim_to(&name, 20),
        FontId::proportional(12.0),
        color,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{} {}", summary.method, summary.name),
        )
    });
    response.clicked()
}
