//! The project tree of the sidebar: its folders and files, and drawing them.

use crate::{chrome, git, name, pal, shortcuts, ui};
use egui::{Color32, Ui};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Tree {
    pub(crate) folders: BTreeMap<std::ffi::OsString, Tree>,
    pub(crate) files: BTreeMap<String, PathBuf>,
    /// The names of the files left out of search and watching.
    pub(crate) excluded_files: BTreeSet<String>,
    /// Marked as left out of listings and search.
    pub(crate) excluded: bool,
    /// The system refused to list it.
    unreadable: bool,
    /// For an excluded directory: what is in it has been read.
    pub(crate) loaded: bool,
}

pub(crate) enum TreeAction {
    Open(PathBuf),
    Search(PathBuf),
    Menu(ui::tree_menu::MenuAction),
}

#[derive(Clone, Copy)]
pub(crate) struct TreeSelection<'a> {
    pub(crate) current: Option<&'a Path>,
    pub(crate) reveal: bool,
    pub(crate) atlas: Option<&'a egui::TextureHandle>,
    pub(crate) git: &'a git::Panel,
    pub(crate) shortcuts: &'a shortcuts::Registry,
}

impl Tree {
    pub(crate) fn insert(&mut self, path: &Path) {
        self.holder(path).files.insert(name(path), path.into());
    }

    /// Add a file the person left out of the project.
    pub(crate) fn insert_excluded(&mut self, path: &Path) {
        let node = self.holder(path);
        node.files.insert(name(path), path.into());
        node.excluded_files.insert(name(path));
    }

    /// The directory a file is in, added with those above it if it is not there.
    fn holder(&mut self, path: &Path) -> &mut Self {
        let mut node = self;
        if let Some(parent) = path.parent() {
            for part in parent.components() {
                node = node
                    .folders
                    .entry(part.as_os_str().to_os_string())
                    .or_default();
            }
        }
        node
    }

    /// Add a directory the files do not lead to: an empty one, or one left out of the listing.
    pub(crate) fn insert_dir(&mut self, directory: &neruvik::Directory) {
        let mut node = self;
        for part in directory.path.components() {
            node = node
                .folders
                .entry(part.as_os_str().to_os_string())
                .or_default();
        }
        node.excluded = directory.excluded;
        node.unreadable = directory.unreadable;
    }

    /// Whether the tree shows this directory.
    pub(crate) fn has_directory(&self, path: &Path) -> bool {
        let mut node = self;
        for part in path.components() {
            let Some(folder) = node.folders.get(part.as_os_str()) else {
                return false;
            };
            node = folder;
        }
        true
    }

    /// Add what was read inside the directory `directory`, and note that it has been read.
    pub(crate) fn insert_contents(&mut self, directory: &Path, scan: &neruvik::Scan) {
        for entry in &scan.directories {
            self.insert_dir(entry);
        }
        for file in &scan.files {
            self.insert(file);
        }
        let mut node = self;
        for part in directory.components() {
            node = node
                .folders
                .entry(part.as_os_str().to_os_string())
                .or_default();
        }
        node.loaded = true;
    }

    /// Update hidden descendants too, so reopening a collapsed root starts one level deep.
    pub(crate) fn set_expanded(&self, ui: &Ui, prefix: &Path, expanded: bool) {
        for (folder, children) in &self.folders {
            let path = prefix.join(folder);
            let id = ui.make_persistent_id(("folder", &path));
            ui.data_mut(|data| data.insert_temp(id, expanded));
            children.set_expanded(ui, &path, expanded);
        }
    }

    /// Draw the folders and files under `prefix` and return the action the user chose.
    /// Each row's rectangle goes to `targets` with its drop destination.
    pub(crate) fn show(
        &self,
        ui: &mut Ui,
        selection: TreeSelection<'_>,
        prefix: &Path,
        targets: &mut Vec<(egui::Rect, PathBuf)>,
        state: &mut ui::tree_menu::TreeState,
    ) -> Option<TreeAction> {
        let TreeSelection {
            atlas,
            git,
            shortcuts,
            ..
        } = selection;
        let mut selected = None;
        let depth = prefix.components().count();
        let visual = chrome::TreeStyle { atlas, depth };
        if state.new_entry_parent() == Some(prefix) {
            selected = state.draw_new_entry(ui, atlas, depth).or(selected);
        }
        for (folder, children) in &self.folders {
            let path = prefix.join(folder);
            let ancestor = selection
                .current
                .is_some_and(|active| active.starts_with(&path));
            let id = ui.make_persistent_id(("folder", &path));
            let mut expanded = ui
                .ctx()
                .data(|data| data.get_temp::<bool>(id))
                .unwrap_or(ancestor);
            let receives_entry = state.new_entry_parent() == Some(path.as_path());
            if (selection.reveal && ancestor) || receives_entry {
                expanded = true;
                ui.data_mut(|data| data.insert_temp(id, true));
            }
            state.apply_fold(ui, id, &path, &mut expanded);
            if state.is_renaming(&path) {
                selected = state.draw_rename(ui, atlas, depth, true).or(selected);
            } else {
                let look = chrome::RowLook {
                    cut: state.is_cut(&path),
                    excluded: children.excluded,
                    unreadable: children.unreadable,
                    picked: state.is_picked(&path),
                };
                let row = visual.folder(ui, id, &folder.to_string_lossy(), expanded, look);
                targets.push((row.rect, path.clone()));
                state.visible.push((path.clone(), true));
                state.pick_on_click(&path, &row.row);
                if let Some(action) =
                    ui::tree_menu::drag_and_drop(ui, &row.row, Some(&path), Some(&path))
                {
                    selected = Some(TreeAction::Menu(action));
                }
                let menu = ui::tree_menu::Target {
                    path: &path,
                    directory: true,
                    excluded: children.excluded,
                    can_paste: state.clipboard.is_some(),
                    shortcuts,
                };
                selected = menu_choice(&row.row, &menu).or(selected);
                if row.search {
                    selected = Some(TreeAction::Search(path.clone()));
                }
                if row.toggle {
                    expanded = !expanded;
                    ui.ctx().data_mut(|data| data.insert_temp(id, expanded));
                }
            }
            if expanded && children.excluded && !children.loaded && !state.loading.contains(&path) {
                // What is in an excluded directory is read when it is opened.
                selected = selected.or(Some(TreeAction::Menu(
                    ui::tree_menu::MenuAction::LoadExcluded(path.clone()),
                )));
            }
            if expanded {
                state.open.insert(path.clone());
                selected = children
                    .show(ui, selection, &path, targets, state)
                    .or(selected);
            }
        }
        for (label, path) in &self.files {
            if state.is_renaming(path) {
                selected = state.draw_rename(ui, atlas, depth, false).or(selected);
                continue;
            }
            let active = selection.current == Some(path);
            let mark = git
                .status
                .as_ref()
                .and_then(|status| status.tree_mark(path));
            let excluded = self.excluded_files.contains(label);
            let look = chrome::RowLook {
                cut: state.is_cut(path),
                excluded,
                picked: state.is_picked(path),
                ..chrome::RowLook::default()
            };
            let row = visual.file_with(ui, path, label, active, mark, look);
            if selection.reveal && active {
                row.scroll_to_me(Some(egui::Align::Center));
            }
            targets.push((row.rect, prefix.to_path_buf()));
            state.visible.push((path.clone(), false));
            state.pick_on_click(path, &row);
            // Dropping beside the files of a directory puts the entry in that directory.
            if let Some(action) = ui::tree_menu::drag_and_drop(ui, &row, Some(path), Some(prefix)) {
                selected = Some(TreeAction::Menu(action));
            }
            let menu = ui::tree_menu::Target {
                path,
                directory: false,
                excluded,
                can_paste: state.clipboard.is_some(),
                shortcuts,
            };
            if let Some(action) = menu_choice(&row, &menu) {
                selected = Some(action);
            } else if row.clicked() {
                selected = Some(TreeAction::Open(path.clone()));
            }
        }
        selected
    }
}

/// What the person chose in the menu of a row, which opens with the right button.
fn menu_choice(row: &egui::Response, target: &ui::tree_menu::Target<'_>) -> Option<TreeAction> {
    let mut chosen = None;
    crate::menu::context(row).show(|ui| chosen = ui::tree_menu::context_menu(ui, target));
    chosen.map(TreeAction::Menu)
}

pub(crate) fn file_badge(path: &Path) -> (&'static str, Color32) {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => ("rs", pal().amber),
        Some("php") => ("php", pal().purple),
        Some("go") => ("go", Color32::LIGHT_BLUE),
        Some("ts" | "tsx") => ("ts", Color32::LIGHT_BLUE),
        Some("js" | "jsx") => ("js", pal().amber),
        Some("vue" | "css" | "html") => ("web", pal().green),
        Some("json" | "toml" | "yaml" | "yml") => ("{}", pal().amber),
        Some("http") => ("api", pal().green),
        _ => ("·", pal().muted),
    }
}
