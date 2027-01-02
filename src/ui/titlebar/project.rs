//! The project button of the title bar, with the recent projects.

use super::super::menu_icons::MenuIcon;
use super::super::menu_list::{self, Row, Side};
use super::super::parts::{self, Part, Strip};
use super::{Action, press, quiet};
use crate::menu;
use crate::theme::{radius, text};
use crate::{App, name, pal, welcome};
use egui::{Key, KeyboardShortcut, Modifiers, PopupCloseBehavior, Rect, Ui, pos2, vec2};
use std::path::Path;

const MENU_WIDTH: f32 = 360.0;
/// How high the recent projects get before they scroll.
const MENU_HEIGHT: f32 = 320.0;
/// The name of a project is cut where it gets wider.
const NAME: f32 = 170.0;
/// The room at the left end of the button and at its right one.
const PADDING: (f32, f32) = (6.0, 4.0);
/// Characters of the folder of a recent project that fit in the menu.
const LOCATION_LENGTH: usize = 44;

/// The folder of a project in at most [`LOCATION_LENGTH`] characters.
fn location(path: &Path) -> String {
    let home = std::env::home_dir();
    super::short_location(path, home.as_deref(), LOCATION_LENGTH)
}

impl App {
    /// The button in the bar from `left` on. Returns where it ends.
    pub(super) fn project_button(
        &self,
        ui: &mut Ui,
        left: f32,
        bar: Rect,
        muted: bool,
    ) -> (f32, Option<Action>) {
        let project = self.workspace.as_ref().map_or_else(
            || t!("titlebar.project.default").into_owned(),
            |workspace| name(workspace.root()),
        );
        let ink = if muted { pal().muted } else { pal().ink };
        let format = text::weighted(text::BODY, text::SEMIBOLD, ink);
        let strip = Strip {
            parts: vec![
                Part::tile(ui, &project, parts::TILE, muted),
                Part::Text(parts::text(ui, &project, format, NAME)),
                Part::Icon(MenuIcon::ChevronDown, pal().muted),
            ],
            gap: 8.0,
        };
        let width = PADDING.0 + strip.width() + PADDING.1;
        let rect = super::control_at(left, width, bar);
        let response = press(ui, rect, "title-project", &project);
        parts::describe(ui, &response, &t!("titlebar.project.tooltip"));
        quiet(ui, &response, menu_list::is_open(&response));
        strip.paint(ui, rect.left() + PADDING.0, rect.center().y);
        parts::inner_ring(ui, &response, radius::CONTROL);
        let anchor = Rect::from_min_max(rect.min, pos2(rect.right(), bar.bottom()));
        let picked = menu_list::popup(
            &response,
            (anchor, Side::Left),
            MENU_WIDTH,
            PopupCloseBehavior::CloseOnClick,
            |ui| self.project_menu(ui),
        );
        if !menu_list::is_open(&response) {
            response.on_hover_text(t!("titlebar.project.tooltip"));
        }
        (rect.right(), picked.flatten())
    }

    fn project_menu(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let current = self.workspace.as_ref().map(crate::Workspace::root);
        if let Some(root) = current {
            // It is open, so there is nothing to press.
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 48.0), egui::Sense::hover());
            current_project(ui, root, rect);
            menu::separator(ui);
        }
        let recent: Vec<_> = self
            .recent
            .iter()
            .filter(|path| current != Some(path.as_path()))
            .collect();
        if !recent.is_empty() {
            menu::caption(ui, &t!("titlebar.project.recent"));
            egui::ScrollArea::vertical()
                .max_height(MENU_HEIGHT)
                .show(ui, |ui| {
                    for path in recent {
                        let project = name(path);
                        let row = Row::new(&project)
                            .lead(Part::tile(ui, &project, menu_list::TILE, false))
                            .strong();
                        let folder = location(path);
                        let (response, pressed) = row.below(&folder).show(ui);
                        response.on_hover_text(welcome::display_path(path));
                        if pressed.is_some() {
                            action = Some(Action::OpenProject(path.clone()));
                        }
                    }
                });
            menu::separator(ui);
        }
        let shelves = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
        let shelves = menu_list::keys(ui, shelves);
        for (icon, label, shortcut, choice) in [
            (
                MenuIcon::Folder,
                t!("titlebar.project.open_folder"),
                "",
                Action::PickProject,
            ),
            (
                MenuIcon::Shelves,
                t!("titlebar.project.shelves"),
                shelves.as_str(),
                Action::Shelves,
            ),
            (
                MenuIcon::X,
                t!("titlebar.project.close"),
                "",
                Action::CloseProject,
            ),
        ] {
            let mut row = Row::new(&label).icon(icon);
            if !shortcut.is_empty() {
                row = row.end(shortcut);
            }
            if row.show(ui).1.is_some() {
                action = Some(choice);
            }
        }
        action
    }
}

/// The open project at the top of the menu.
fn current_project(ui: &Ui, root: &Path, rect: Rect) {
    let project = name(root);
    let y = rect.center().y;
    let left = rect.left() + 10.0;
    Part::tile(ui, &project, menu_list::TILE, false).paint(ui, left, y);
    let text_left = left + menu_list::TILE + 10.0;
    let room = rect.right() - 36.0 - text_left;
    let title = parts::name(ui, &project, pal().ink, room);
    parts::paint_text(ui, &title, text_left, y - 8.0);
    let folder = parts::plain(ui, &location(root), text::CAPTION, pal().muted);
    parts::paint_text(ui, &folder, text_left, y + 8.0);
    Part::Icon(MenuIcon::Check, pal().accent).paint(ui, rect.right() - 26.0, y);
}
