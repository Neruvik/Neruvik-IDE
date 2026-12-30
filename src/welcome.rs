use super::{
    App, Color32, FontId, Frame, Key, Path, PathBuf, RichText, Ui, bar, chrome, fs, name, pal,
    workspace,
};
use crate::button::{ActionButton, IconButton};
use crate::card::Card;
use crate::link::Link;
use crate::menu;
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::control;
use crate::theme::text;

/// Permanent invite to the IDE's Discord community.
pub(crate) const COMMUNITY_URL: &str = "https://discord.gg/TZbCuDYDuZ";

const CARD: f32 = 66.0;
const BADGES: [Color32; 6] = [
    Color32::from_rgb(94, 129, 232),
    Color32::from_rgb(160, 110, 220),
    Color32::from_rgb(52, 163, 140),
    Color32::from_rgb(214, 128, 72),
    Color32::from_rgb(208, 92, 136),
    Color32::from_rgb(118, 170, 72),
];

#[derive(Default)]
pub struct Screen {
    query: String,
    selected: usize,
    focused: bool,
}

pub fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text
    }
}

fn badge_color(label: &str) -> Color32 {
    let sum = label.bytes().fold(0usize, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(usize::from(byte))
    });
    BADGES[sum % BADGES.len()]
}

fn matches(path: &Path, query: &str) -> bool {
    query.is_empty() || display_path(path).to_lowercase().contains(query)
}

enum Choice {
    Open(PathBuf),
    Remove(PathBuf),
    Pick,
}

impl App {
    pub(super) fn save_recent(&mut self) {
        let Some(path) = &self.recent_path else {
            return;
        };
        if let Some(parent) = path.parent()
            && let Err(error) =
                fs::create_dir_all(parent).and_then(|()| workspace::write_json(path, &self.recent))
        {
            self.status = error.to_string();
        }
    }

    pub(super) fn welcome(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        Self::welcome_titlebar(root);
        egui::Panel::left("welcome-side")
            .exact_size(236.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal().side)
                    .inner_margin(egui::Margin::symmetric(20, 24)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::vec2(40.0, 40.0)));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Neruvik").strong().size(text::HEADING));
                        ui.label(
                            RichText::new(env!("CARGO_PKG_VERSION"))
                                .size(text::SMALL)
                                .color(pal().muted),
                        );
                    });
                });
                ui.add_space(22.0);
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 32.0),
                    egui::Sense::hover(),
                );
                ui.painter().rect_filled(rect, 7.0, pal().active);
                ui.painter().text(
                    egui::pos2(rect.left() + 12.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &t!("welcome.projects"),
                    FontId::proportional(text::BODY),
                    pal().accent,
                );
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add(Link::web(t!("welcome.community"), COMMUNITY_URL));
                });
            });
        let mut choice = None;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal().base)
                    .inner_margin(egui::Margin::symmetric(32, 24)),
            )
            .show(root, |ui| {
                if self.recent.is_empty() {
                    choice = self.welcome_empty(ui);
                } else {
                    choice = self.welcome_projects(ui);
                }
                if !self.status.is_empty() {
                    ui.add_space(10.0);
                    Message::error(&self.status).show(ui);
                }
            });
        match choice {
            Some(Choice::Open(path)) if path.is_dir() => self.open_project(&path, ctx),
            Some(Choice::Open(path)) => {
                self.status = t!("welcome.missing_folder", path = display_path(&path)).into_owned();
            }
            Some(Choice::Remove(path)) => {
                self.recent.retain(|item| item != &path);
                self.save_recent();
            }
            Some(Choice::Pick) => self.pick_project(ctx),
            None => {}
        }
    }

    pub(super) fn welcome_titlebar(root: &mut Ui) {
        let ctx = &root.ctx().clone();
        egui::Panel::top("welcome-title")
            .exact_size(38.0)
            .frame(bar(pal().chrome))
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(6.0);
                    chrome::window_buttons(ui, ctx);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        chrome::windows_controls(ui, ctx);
                        let (_, drag) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 30.0),
                            egui::Sense::click_and_drag(),
                        );
                        if drag.drag_started() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                        if drag.double_clicked() {
                            let maximized =
                                ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }
                    });
                });
            });
    }

    fn welcome_empty(&mut self, ui: &mut Ui) -> Option<Choice> {
        let mut choice = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.28).max(20.0));
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), egui::vec2(64.0, 64.0)));
            }
            ui.add_space(14.0);
            ui.label(
                RichText::new(t!("welcome.title"))
                    .strong()
                    .size(crate::theme::text::TITLE),
            );
            ui.add_space(6.0);
            ui.label(RichText::new(t!("welcome.subtitle")).color(pal().muted));
            ui.add_space(18.0);
            if ui
                .add(ActionButton::primary(t!("welcome.open_project")).min_width(160.0))
                .clicked()
            {
                choice = Some(Choice::Pick);
            }
        });
        choice
    }

    fn welcome_projects(&mut self, ui: &mut Ui) -> Option<Choice> {
        let mut choice = None;
        ui.horizontal(|ui| {
            let open_width = 96.0;
            let input_width = ui.available_width() - open_width - ui.spacing().item_spacing.x;
            let input = ui.add(
                TextField::search(&mut self.welcome.query)
                    .hint(t!("welcome.search_hint"))
                    .width(input_width),
            );
            if !std::mem::replace(&mut self.welcome.focused, true) {
                input.request_focus();
            }
            if input.changed() {
                self.welcome.selected = 0;
            }
            if ui
                .add(ActionButton::primary(t!("common.open_ellipsis")).min_width(open_width))
                .clicked()
            {
                choice = Some(Choice::Pick);
            }
        });
        ui.add_space(16.0);
        let query = self.welcome.query.trim().to_lowercase();
        let visible: Vec<PathBuf> = self
            .recent
            .iter()
            .filter(|path| matches(path, &query))
            .cloned()
            .collect();
        if visible.is_empty() {
            ui.label(RichText::new(t!("welcome.no_matches")).color(pal().muted));
            return choice;
        }
        let count = visible.len();
        self.welcome.selected = self.welcome.selected.min(count - 1);
        let (down, up, enter) = ui.input(|input| {
            (
                input.key_pressed(Key::ArrowDown),
                input.key_pressed(Key::ArrowUp),
                input.key_pressed(Key::Enter),
            )
        });
        if down {
            self.welcome.selected = (self.welcome.selected + 1) % count;
        }
        if up {
            self.welcome.selected = (self.welcome.selected + count - 1) % count;
        }
        if enter {
            choice = Some(Choice::Open(visible[self.welcome.selected].clone()));
        }
        // Room for the ring around the card with the focus.
        let ring = control::RING_GAP + control::RING;
        let area = ui.available_rect_before_wrap().expand(ring);
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(ui.available_height() - 30.0)
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(ring).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        for (index, path) in visible.iter().enumerate() {
                            let selected = index == self.welcome.selected;
                            if let Some(picked) = project_card(ui, path, selected) {
                                choice = Some(picked);
                            }
                        }
                    });
                });
        });
        choice
    }
}

fn project_card(ui: &mut Ui, path: &Path, selected: bool) -> Option<Choice> {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), CARD), egui::Sense::click());
    let label = name(path);
    let shown = display_path(path);
    let exists = path.is_dir();
    let card = Card::new().selected(selected).problem(!exists);
    card.describe(ui, &response, &label);
    card.paint(ui, &response);
    let badge = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 30.0, rect.center().y),
        egui::vec2(34.0, 34.0),
    );
    ui.painter().rect_filled(
        badge,
        8.0,
        if exists {
            badge_color(&label)
        } else {
            pal().line
        },
    );
    ui.painter().text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        label
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .collect::<String>(),
        FontId::proportional(text::HEADING),
        pal().ink,
    );
    let text = ui
        .painter()
        .with_clip_rect(rect.shrink2(egui::vec2(40.0, 0.0)));
    text.text(
        egui::pos2(rect.left() + 60.0, rect.top() + 23.0),
        egui::Align2::LEFT_CENTER,
        &label,
        FontId::proportional(text::HEADING),
        if exists { pal().ink } else { pal().muted },
    );
    text.text(
        egui::pos2(rect.left() + 60.0, rect.top() + 44.0),
        egui::Align2::LEFT_CENTER,
        if exists {
            shown.clone()
        } else {
            t!("welcome.missing_folder_short", path = shown).into_owned()
        },
        FontId::proportional(text::SMALL),
        if exists { pal().muted } else { pal().error },
    );
    let remove = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 22.0, rect.center().y),
        egui::Vec2::splat(control::TOOLBAR),
    );
    let mut choice = None;
    if response.hovered() || ui.rect_contains_pointer(remove) {
        let id = ui.scope_id().with(("forget", path));
        let close = IconButton::close(t!("welcome.remove")).show_at(ui, id, remove);
        if close.clicked() {
            return Some(Choice::Remove(path.to_path_buf()));
        }
    }
    let response = response.on_hover_text(&shown);
    if response.clicked() {
        choice = Some(Choice::Open(path.to_path_buf()));
    }
    menu::context(&response).show(|ui| {
        if menu::item(ui, t!("common.open")).clicked() {
            choice = Some(Choice::Open(path.to_path_buf()));
            ui.close();
        }
        if menu::item(ui, t!("welcome.remove")).clicked() {
            choice = Some(Choice::Remove(path.to_path_buf()));
            ui.close();
        }
    });
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Context;
    use std::io;

    #[test]
    fn windows_verbatim_prefixes_are_hidden() {
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\wsl.localhost\Ubuntu\home\me\neruvik")),
            r"\\wsl.localhost\Ubuntu\home\me\neruvik"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\C:\Users\me\neruvik")),
            r"C:\Users\me\neruvik"
        );
        assert_eq!(
            display_path(Path::new("/home/me/neruvik")),
            "/home/me/neruvik"
        );
    }

    #[test]
    fn a_single_recent_project_opens_and_closing_returns_to_the_list() -> io::Result<()> {
        // Not in a temporary folder, which a project is not remembered from.
        let project = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.recent = vec![dunce::canonicalize(project.path())?];
        app.open_single_recent(&ctx);
        assert!(app.workspace.is_some());

        app.close_project();
        assert!(app.workspace.is_none());
        assert_eq!(app.recent.len(), 1);

        app.recent.push(project.path().join("missing"));
        app.open_single_recent(&ctx);
        assert!(app.workspace.is_none());
        Ok(())
    }
}
