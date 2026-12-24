//! The context menu of the project tree and the field that names a new or renamed entry.

use std::path::{Path, PathBuf};

use egui::{Button, Key, Sense, Stroke, TextEdit, Ui, vec2};

use super::menu_icons::{self, MenuIcon};

use crate::shortcuts::{CommandId, Scope, tree};
use crate::tree_ops::{NameError, PathStyle};
use crate::{FontId, TreeAction, chrome, pal};

pub(crate) enum MenuAction {
    New {
        parent: PathBuf,
        directory: bool,
    },
    Cut(PathBuf),
    Copy(PathBuf),
    CopyPath(PathBuf, PathStyle),
    Paste(PathBuf),
    /// Move an entry into a directory, as dragging it there does.
    Move {
        path: PathBuf,
        into: PathBuf,
    },
    Rename(PathBuf),
    /// Ask before removing an entry; `directory` says what it is.
    Delete {
        path: PathBuf,
        directory: bool,
    },
    ConfirmDelete(PathBuf),
    Reveal(PathBuf),
    /// Read the project again, including the excluded directories that were opened, and the
    /// one this path is in.
    Reload(PathBuf),
    /// Read what is in an excluded directory, which an ordinary reading leaves out.
    LoadExcluded(PathBuf),
    SetExcluded(PathBuf, bool),
    /// Open the list of what is excluded, in the settings.
    ShowExclusions,
    Commit,
    Cancel,
}

/// What `Cut` or `Copy` took from the tree, waiting for `Paste`.
pub(crate) struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

pub(crate) enum EditKind {
    New { parent: PathBuf, directory: bool },
    Rename(PathBuf),
}

/// The name being typed for a new or renamed entry.
pub(crate) struct Edit {
    pub kind: EditKind,
    pub text: String,
    pub error: Option<String>,
    /// The field has not taken the keyboard yet.
    pub fresh: bool,
}

impl Edit {
    pub fn new(kind: EditKind, text: String) -> Self {
        Self {
            kind,
            text,
            error: None,
            fresh: true,
        }
    }
}

#[derive(Default)]
pub(crate) struct TreeState {
    pub clipboard: Option<Clipboard>,
    pub edit: Option<Edit>,
    /// The entry the person is being asked to confirm removing, and whether it is a directory.
    pub confirm_delete: Option<(PathBuf, bool)>,
    /// Excluded directories whose contents are being read.
    pub loading: std::collections::BTreeSet<PathBuf>,
    /// Where a deleted entry goes: the system trash, unless a test or a QA run says otherwise.
    pub disposal: crate::tree_ops::Disposal,
    /// The row the keyboard shortcuts act on: the last one clicked.
    pub selected: Option<PathBuf>,
    /// The rows drawn this frame, from the top, for the arrow keys.
    pub visible: Vec<(PathBuf, bool)>,
    /// Where the tree was drawn last frame, to tell a press in it from one elsewhere.
    pub area: Option<egui::Rect>,
    /// The directories drawn open this frame.
    pub open: std::collections::BTreeSet<PathBuf>,
    /// A folding the keyboard asked for, which the row of that directory applies.
    pub fold: Option<(PathBuf, bool)>,
}

impl TreeState {
    /// The directory a new entry is being named in.
    pub fn new_entry_parent(&self) -> Option<&Path> {
        match &self.edit {
            Some(Edit {
                kind: EditKind::New { parent, .. },
                ..
            }) => Some(parent),
            _ => None,
        }
    }

    /// A click, or a click that opens the menu, picks the row for the keyboard.
    pub fn pick_on_click(&mut self, path: &Path, response: &egui::Response) {
        if response.clicked() || response.secondary_clicked() {
            self.selected = Some(path.to_path_buf());
        }
    }

    /// Apply a folding asked for by the keyboard to the directory that is being drawn.
    pub fn apply_fold(&mut self, ui: &Ui, id: egui::Id, path: &Path, expanded: &mut bool) {
        if let Some((_, open)) = self.fold.take_if(|(target, _)| target == path) {
            *expanded = open;
            ui.data_mut(|data| data.insert_temp(id, open));
        }
    }

    /// Left closes an open directory, or goes to the one holding the row; Right opens a
    /// closed directory, or goes into an open one.
    pub fn step_sideways(&mut self, right: bool) {
        let Some((path, directory)) = self
            .selection()
            .map(|(path, dir)| (path.to_path_buf(), dir))
        else {
            return;
        };
        let open = directory && self.open.contains(&path);
        if right {
            if directory && !open {
                self.fold = Some((path, true));
            } else if open {
                let index = self.visible.iter().position(|(row, _)| *row == path);
                if let Some((child, _)) = index.and_then(|index| self.visible.get(index + 1))
                    && child.starts_with(&path)
                {
                    self.selected = Some(child.clone());
                }
            }
        } else if open {
            self.fold = Some((path, false));
        } else if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            self.selected = Some(parent.to_path_buf());
        }
    }

    pub fn is_picked(&self, path: &Path) -> bool {
        self.selected.as_deref() == Some(path)
    }

    /// Move the selected row by `step` rows, or pick the first one when there is none.
    pub fn move_selection(&mut self, step: isize) {
        let current = self
            .selected
            .as_ref()
            .and_then(|path| self.visible.iter().position(|(row, _)| row == path));
        let next = match current {
            Some(index) => index
                .saturating_add_signed(step)
                .min(self.visible.len().saturating_sub(1)),
            None => 0,
        };
        if let Some((path, _)) = self.visible.get(next) {
            self.selected = Some(path.clone());
        }
    }

    /// The selected row and whether it is a directory, when it is on screen.
    pub fn selection(&self) -> Option<(&Path, bool)> {
        let selected = self.selected.as_deref()?;
        self.visible
            .iter()
            .find(|(row, _)| row == selected)
            .map(|(row, directory)| (row.as_path(), *directory))
    }

    /// An entry was moved or renamed: the selection goes with it.
    pub fn follow(&mut self, old: &Path, new: &Path) {
        if let Some(rest) = self
            .selected
            .as_deref()
            .and_then(|path| path.strip_prefix(old).ok())
        {
            self.selected = Some(new.join(rest));
        }
    }

    pub fn is_renaming(&self, path: &Path) -> bool {
        matches!(&self.edit, Some(Edit { kind: EditKind::Rename(target), .. }) if target == path)
    }

    /// The field for the name of a new entry, at the top of its directory.
    pub fn draw_new_entry(
        &mut self,
        ui: &mut Ui,
        atlas: Option<&egui::TextureHandle>,
        depth: usize,
    ) -> Option<TreeAction> {
        let edit = self.edit.as_mut()?;
        let directory = matches!(
            edit.kind,
            EditKind::New {
                directory: true,
                ..
            }
        );
        edit_row(ui, atlas, depth, directory, edit).map(TreeAction::Menu)
    }

    /// The field that replaces the row of the entry being renamed.
    pub fn draw_rename(
        &mut self,
        ui: &mut Ui,
        atlas: Option<&egui::TextureHandle>,
        depth: usize,
        directory: bool,
    ) -> Option<TreeAction> {
        let edit = self.edit.as_mut()?;
        edit_row(ui, atlas, depth, directory, edit).map(TreeAction::Menu)
    }

    pub fn is_cut(&self, path: &Path) -> bool {
        self.clipboard.as_ref().is_some_and(|clipboard| {
            clipboard.cut && clipboard.paths.iter().any(|cut| path.starts_with(cut))
        })
    }
}

/// The row a menu was opened on. An empty `path` is the project itself.
pub(crate) struct Target<'a> {
    pub path: &'a Path,
    pub directory: bool,
    pub excluded: bool,
    pub can_paste: bool,
    pub shortcuts: &'a crate::shortcuts::Registry,
}

impl Target<'_> {
    fn is_root(&self) -> bool {
        self.path.as_os_str().is_empty()
    }

    /// Where a new entry or a paste lands: the directory itself, or the one holding a file.
    pub fn container(&self) -> PathBuf {
        if self.directory {
            self.path.to_path_buf()
        } else {
            self.path.parent().map_or_default(Path::to_path_buf)
        }
    }
}

/// The name of the program the system shows files in, for the "Open in" entry.
fn file_manager() -> String {
    if cfg!(target_os = "macos") {
        t!("tree.menu.open_in.finder").into_owned()
    } else if cfg!(target_os = "windows") {
        t!("tree.menu.open_in.explorer").into_owned()
    } else {
        t!("tree.menu.open_in.files").into_owned()
    }
}

/// Where a label starts, from the left edge of its row: the icon column of the design.
pub(super) const LABEL_INSET: f32 = 28.0;
/// The widths of the menu and of its submenus, as in the design.
pub(super) const MENU_WIDTH: f32 = 220.0;
const SUBMENU_WIDTH: f32 = 190.0;
/// The height of a row of the menu, as in the design.
pub(super) const ROW_HEIGHT: f32 = 26.0;

/// Style a menu, or a submenu, like the design: rows of 26 points with room for an icon on
/// the left, the active color under the pointer, and thin separators. Each submenu is a
/// new `Ui`, so it has to be styled again.
pub(super) fn style_menu(ui: &mut Ui, width: f32) {
    // A fixed width: rows and separators fill what is available, so without one the popup
    // would grow to the width of the window.
    ui.set_width(width);
    let spacing = ui.spacing_mut();
    spacing.button_padding = vec2(LABEL_INSET, 0.0);
    spacing.interact_size.y = ROW_HEIGHT;
    spacing.item_spacing.y = 0.0;
    let palette = pal();
    let visuals = ui.visuals_mut();
    visuals.widgets.hovered.weak_bg_fill = palette.active;
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.fg_stroke.color = palette.active_ink;
    visuals.widgets.active.weak_bg_fill = palette.active;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke.color = palette.active_ink;
    visuals.widgets.open.weak_bg_fill = palette.active;
    visuals.widgets.open.fg_stroke.color = palette.active_ink;
    for widget in [
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = egui::CornerRadius::same(5);
    }
}

/// A thin line between groups, with room above and below it.
pub(super) fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(2.0),
        rect.center().y,
        Stroke::new(1.0_f32, pal().soft_line),
    );
}

pub(super) fn mark(ui: &Ui, response: &egui::Response, icon: Option<MenuIcon>, enabled: bool) {
    if let Some(icon) = icon {
        let center = egui::pos2(response.rect.left() + 14.0, response.rect.center().y);
        let color = if enabled {
            pal().muted
        } else {
            pal().muted.gamma_multiply(0.5)
        };
        menu_icons::paint(
            ui,
            egui::Rect::from_center_size(center, vec2(14.0, 14.0)),
            icon,
            color,
        );
    }
}

pub(super) fn entry(ui: &mut Ui, label: &str, icon: Option<MenuIcon>, enabled: bool) -> bool {
    shortcut_entry(ui, label, icon, enabled, None)
}

/// An entry of the tree menu with the shortcut its command has when the tree has the focus.
fn keyed(
    ui: &mut Ui,
    target: &Target<'_>,
    command: &CommandId,
    label: &str,
    icon: Option<MenuIcon>,
    enabled: bool,
) -> bool {
    let keys = target
        .shortcuts
        .shortcut_of(Scope::Tree, command)
        .map(|shortcut| ui.ctx().format_shortcut(&shortcut));
    shortcut_entry(ui, label, icon, enabled, keys)
}

fn shortcut_entry(
    ui: &mut Ui,
    label: &str,
    icon: Option<MenuIcon>,
    enabled: bool,
    shortcut: Option<String>,
) -> bool {
    let mut button = Button::new(label);
    if let Some(shortcut) = shortcut {
        button = button.shortcut_text(shortcut);
    }
    let response = ui.add_enabled(enabled, button);
    // The name of the entry stays its label, whatever shortcut is drawn beside it.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    mark(ui, &response, icon, enabled);
    let clicked = response.clicked();
    if clicked {
        ui.close();
    }
    clicked
}

pub(super) fn submenu(
    ui: &mut Ui,
    label: String,
    icon: Option<MenuIcon>,
    add: impl FnOnce(&mut Ui),
) {
    let response = ui
        .menu_button(label, |ui| {
            style_menu(ui, SUBMENU_WIDTH);
            add(ui);
        })
        .response;
    mark(ui, &response, icon, true);
}

/// Draw the menu of a tree row and return what the person chose.
pub(crate) fn context_menu(ui: &mut Ui, target: &Target<'_>) -> Option<MenuAction> {
    style_menu(ui, MENU_WIDTH);
    let mut action = None;
    let container = target.container();
    submenu(
        ui,
        t!("tree.menu.new").into_owned(),
        Some(MenuIcon::FilePlus),
        |ui| {
            if entry(
                ui,
                &t!("tree.menu.new_folder"),
                Some(MenuIcon::FolderPlus),
                true,
            ) {
                action = Some(MenuAction::New {
                    parent: container.clone(),
                    directory: true,
                });
            }
            if entry(
                ui,
                &t!("tree.menu.new_file"),
                Some(MenuIcon::FilePlus),
                true,
            ) {
                action = Some(MenuAction::New {
                    parent: container.clone(),
                    directory: false,
                });
            }
        },
    );
    separator(ui);
    if !target.is_root() {
        action = clipboard_entries(ui, target).or(action);
    }
    if keyed(
        ui,
        target,
        &tree::PASTE,
        &t!("tree.menu.paste"),
        Some(MenuIcon::Paste),
        target.can_paste,
    ) {
        action = Some(MenuAction::Paste(container));
    }
    separator(ui);
    if !target.is_root() {
        action = edit_entries(ui, target).or(action);
        separator(ui);
    }
    submenu(ui, t!("tree.menu.open_in").into_owned(), None, |ui| {
        if entry(ui, &file_manager(), Some(MenuIcon::Folder), true) {
            action = Some(MenuAction::Reveal(target.path.to_path_buf()));
        }
    });
    separator(ui);
    if entry(ui, &t!("tree.menu.reload"), Some(MenuIcon::Refresh), true) {
        action = Some(MenuAction::Reload(target.path.to_path_buf()));
    }
    if !target.is_root() {
        let label = if target.directory {
            t!("tree.menu.mark_as")
        } else {
            t!("tree.menu.mark_file_as")
        };
        submenu(ui, label.into_owned(), None, |ui| {
            let mut excluded = target.excluded;
            if ui
                .checkbox(&mut excluded, t!("tree.menu.mark_as.excluded"))
                .changed()
            {
                action = Some(MenuAction::SetExcluded(target.path.to_path_buf(), excluded));
                ui.close();
            }
            if entry(ui, &t!("tree.menu.show_exclusions"), None, true) {
                action = Some(MenuAction::ShowExclusions);
            }
        });
    }
    action
}

/// Cut, Copy and Copy Path, which only an entry of the project has.
fn clipboard_entries(ui: &mut Ui, target: &Target<'_>) -> Option<MenuAction> {
    let mut action = None;
    if keyed(
        ui,
        target,
        &tree::CUT,
        &t!("tree.menu.cut"),
        Some(MenuIcon::Scissors),
        true,
    ) {
        action = Some(MenuAction::Cut(target.path.to_path_buf()));
    }
    if keyed(
        ui,
        target,
        &tree::COPY,
        &t!("tree.menu.copy"),
        Some(MenuIcon::Copy),
        true,
    ) {
        action = Some(MenuAction::Copy(target.path.to_path_buf()));
    }
    submenu(ui, t!("tree.menu.copy_path").into_owned(), None, |ui| {
        for (style, label) in [
            (PathStyle::Absolute, t!("tree.menu.copy_path.absolute")),
            (PathStyle::Relative, t!("tree.menu.copy_path.relative")),
        ] {
            if entry(ui, &label, None, true) {
                action = Some(MenuAction::CopyPath(target.path.to_path_buf(), style));
            }
        }
    });
    action
}

/// Rename and Delete.
fn edit_entries(ui: &mut Ui, target: &Target<'_>) -> Option<MenuAction> {
    let mut action = None;
    if keyed(
        ui,
        target,
        &tree::RENAME,
        &t!("tree.menu.rename"),
        None,
        true,
    ) {
        action = Some(MenuAction::Rename(target.path.to_path_buf()));
    }
    if keyed(
        ui,
        target,
        &tree::DELETE,
        &t!("tree.menu.delete"),
        Some(MenuIcon::Trash),
        true,
    ) {
        action = Some(MenuAction::Delete {
            path: target.path.to_path_buf(),
            directory: target.directory,
        });
    }
    action
}

/// Whether dragging `path` into `into` would change anything: not into itself or one of
/// its own directories, and not into the directory it is already in.
fn can_move_into(path: &Path, into: &Path) -> bool {
    !into.starts_with(path) && path.parent() != Some(into)
}

/// Let a row be dragged. Returns what to do with an entry that was dropped on `row`, which
/// stands for the directory `into`: a directory row, a file row (its own directory), or the
/// empty space under the tree (the project itself).
pub(crate) fn drag_and_drop(
    ui: &Ui,
    row: &egui::Response,
    dragged: Option<&Path>,
    into: Option<&Path>,
) -> Option<MenuAction> {
    if let Some(path) = dragged {
        row.dnd_set_drag_payload(path.to_path_buf());
    }
    let into = into?;
    if let Some(hovered) = row.dnd_hover_payload::<PathBuf>()
        && can_move_into(&hovered, into)
    {
        ui.painter().rect_stroke(
            row.rect,
            7.0,
            Stroke::new(1.0_f32, pal().accent),
            egui::StrokeKind::Inside,
        );
    }
    let dropped = row.dnd_release_payload::<PathBuf>()?;
    can_move_into(&dropped, into).then(|| MenuAction::Move {
        path: dropped.as_ref().clone(),
        into: into.to_path_buf(),
    })
}

/// Name what is being dragged next to the pointer.
pub(crate) fn drag_label(ctx: &egui::Context) {
    let Some(path) = egui::DragAndDrop::payload::<PathBuf>(ctx) else {
        return;
    };
    egui::Tooltip::always_open(
        ctx.clone(),
        egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("tree-drag")),
        egui::Id::unique("tree-drag-label"),
        egui::PopupAnchor::Pointer,
    )
    .show(|ui| {
        ui.label(crate::name(&path));
    });
}

/// Ask whether to move `path` to the system trash.
pub(crate) fn delete_dialog(
    ctx: &egui::Context,
    path: &Path,
    directory: bool,
) -> Option<MenuAction> {
    let name = crate::name(path);
    let mut choice = None;
    egui::Window::new(t!("tree.delete.title"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_max_width(340.0);
            let message = if directory {
                t!("tree.delete.directory", name = name)
            } else {
                t!("tree.delete.file", name = name)
            };
            ui.label(message);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let delete = egui::Button::new(
                    egui::RichText::new(t!("tree.delete.confirm")).color(pal().on_accent),
                )
                .fill(pal().error);
                if ui.add(delete).clicked() {
                    choice = Some(MenuAction::ConfirmDelete(path.to_path_buf()));
                }
                if ui.button(t!("tree.delete.cancel")).clicked() {
                    choice = Some(MenuAction::Cancel);
                }
            });
        });
    if ctx.input(|input| input.key_pressed(Key::Escape)) {
        choice = Some(MenuAction::Cancel);
    }
    choice
}

/// The explanation of a name that cannot be used.
pub(crate) fn name_error(error: NameError) -> String {
    match error {
        NameError::Empty => t!("tree.error.empty"),
        NameError::Separator => t!("tree.error.separator"),
        NameError::Reserved => t!("tree.error.reserved"),
        NameError::Dots => t!("tree.error.dots"),
        NameError::Trailing => t!("tree.error.trailing"),
    }
    .into_owned()
}

/// Draw the field for a name at the place the entry will take in the tree.
pub(crate) fn edit_row(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    depth: usize,
    directory: bool,
    edit: &mut Edit,
) -> Option<MenuAction> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 29.0), Sense::hover());
    let x = rect.left() + 14.0 + depth.min(12) as f32 * 15.0;
    if directory {
        chrome::paint_icon(
            ui,
            atlas,
            8,
            egui::pos2(x + 19.0, rect.center().y),
            14.0,
            pal().muted,
        );
    } else {
        crate::file_kind::paint(
            ui,
            egui::pos2(x + crate::file_kind::ICON_CENTER, rect.center().y),
            crate::file_kind::FileKind::of(Path::new(&edit.text)),
            1.0,
        );
    }
    let field = egui::Rect::from_min_max(
        egui::pos2(x + 31.0, rect.top() + 3.0),
        egui::pos2(rect.right() - 4.0, rect.bottom() - 3.0),
    );
    let id = ui.make_persistent_id(("tree-name", directory));
    let response = ui.put(
        field,
        TextEdit::singleline(&mut edit.text)
            .id(id)
            .font(FontId::proportional(13.0))
            .hint_text(if directory {
                t!("tree.edit.folder_hint")
            } else {
                t!("tree.edit.file_hint")
            }),
    );
    if edit.error.is_some() {
        ui.painter().rect_stroke(
            field,
            4.0,
            egui::Stroke::new(1.5_f32, pal().error),
            egui::StrokeKind::Outside,
        );
    }
    if std::mem::take(&mut edit.fresh) {
        response.request_focus();
        select_stem(ui.ctx(), id, &edit.text);
    }
    if let Some(message) = &edit.error {
        ui.label(egui::RichText::new(message).size(11.0).color(pal().error));
    }
    if response.changed() {
        edit.error = None;
    }
    if ui.input(|input| input.key_pressed(Key::Escape)) {
        return Some(MenuAction::Cancel);
    }
    if response.lost_focus() {
        let enter = ui.input(|input| input.key_pressed(Key::Enter));
        return Some(if enter {
            MenuAction::Commit
        } else {
            MenuAction::Cancel
        });
    }
    None
}

/// Select the name without its extension, as renaming usually keeps the extension.
fn select_stem(ctx: &egui::Context, id: egui::Id, text: &str) {
    let stem = text
        .rfind('.')
        .filter(|dot| *dot > 0)
        .map_or(text.chars().count(), |dot| text[..dot].chars().count());
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(stem),
        )));
    state.store(ctx, id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_must_change_something() {
        assert!(can_move_into(Path::new("README.md"), Path::new("src")));
        assert!(can_move_into(Path::new("src/lib.rs"), Path::new("")));
        assert!(!can_move_into(Path::new("src/lib.rs"), Path::new("src")));
        assert!(!can_move_into(Path::new("README.md"), Path::new("")));
        assert!(!can_move_into(Path::new("src"), Path::new("src/ui")));
        assert!(!can_move_into(Path::new("src"), Path::new("src")));
        assert!(can_move_into(Path::new("src"), Path::new("srcs")));
    }

    #[test]
    fn a_cut_directory_dims_what_is_inside_it() {
        let state = TreeState {
            clipboard: Some(Clipboard {
                paths: vec![PathBuf::from("src")],
                cut: true,
            }),
            edit: None,
            confirm_delete: None,
            loading: std::collections::BTreeSet::default(),
            disposal: crate::tree_ops::Disposal::default(),
            ..TreeState::default()
        };
        assert!(state.is_cut(Path::new("src")));
        assert!(state.is_cut(Path::new("src/lib.rs")));
        assert!(!state.is_cut(Path::new("srcs/lib.rs")));
        let copied = TreeState {
            clipboard: Some(Clipboard {
                paths: vec![PathBuf::from("src")],
                cut: false,
            }),
            edit: None,
            confirm_delete: None,
            loading: std::collections::BTreeSet::default(),
            disposal: crate::tree_ops::Disposal::default(),
            ..TreeState::default()
        };
        assert!(!copied.is_cut(Path::new("src")));
    }

    #[test]
    fn paste_and_new_land_in_the_directory_or_beside_the_file() {
        let shortcuts = crate::shortcuts::Registry::default();
        let directory = Target {
            path: Path::new("src/ui"),
            directory: true,
            excluded: false,
            can_paste: true,
            shortcuts: &shortcuts,
        };
        assert_eq!(directory.container(), Path::new("src/ui"));
        let file = Target {
            path: Path::new("src/lib.rs"),
            directory: false,
            excluded: false,
            can_paste: true,
            shortcuts: &shortcuts,
        };
        assert_eq!(file.container(), Path::new("src"));
        let top = Target {
            path: Path::new("Cargo.toml"),
            directory: false,
            excluded: false,
            can_paste: false,
            shortcuts: &shortcuts,
        };
        assert_eq!(top.container(), Path::new(""));
    }

    #[test]
    fn arrows_move_the_selection_and_stop_at_the_ends() {
        let mut state = TreeState {
            visible: ["a", "b", "c"]
                .map(|name| (PathBuf::from(name), false))
                .to_vec(),
            ..TreeState::default()
        };
        state.move_selection(1);
        assert_eq!(state.selected.as_deref(), Some(Path::new("a")));
        state.move_selection(1);
        state.move_selection(1);
        state.move_selection(1);
        assert_eq!(state.selected.as_deref(), Some(Path::new("c")));
        state.move_selection(-1);
        assert_eq!(state.selected.as_deref(), Some(Path::new("b")));
        state.follow(Path::new("b"), Path::new("d"));
        assert_eq!(state.selected.as_deref(), Some(Path::new("d")));
    }

    #[test]
    fn left_and_right_fold_or_walk_the_tree() {
        let mut state = TreeState {
            visible: vec![
                (PathBuf::from("src"), true),
                (PathBuf::from("src/lib.rs"), false),
            ],
            open: [PathBuf::from("src")].into(),
            selected: Some(PathBuf::from("src")),
            ..TreeState::default()
        };
        state.step_sideways(false);
        assert_eq!(state.fold, Some((PathBuf::from("src"), false)));
        state.fold = None;
        state.step_sideways(true);
        assert_eq!(state.selected.as_deref(), Some(Path::new("src/lib.rs")));
        state.step_sideways(false);
        assert_eq!(state.selected.as_deref(), Some(Path::new("src")));
        state.open.clear();
        state.step_sideways(true);
        assert_eq!(state.fold, Some((PathBuf::from("src"), true)));
    }
}
