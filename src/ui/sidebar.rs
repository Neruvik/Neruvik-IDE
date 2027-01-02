use crate::button::{ActionButton, IconButton};
use crate::empty_state::{EmptyState, open_project};
use crate::menu;
use crate::panel_header::PanelHeader;
use crate::theme;
use crate::ui::menu_icons::MenuIcon;
use crate::ui::menu_list::{self, Row};
use crate::ui::parts::{self, Part};
use std::borrow::Cow;

use crate::chrome::TreeStyle;
use crate::ui::tree_menu;
use crate::{
    App, BTreeMap, Context, Key, Path, PathBuf, Sidebar, TreeAction, TreeSelection, Ui, caption,
    fs, name, pal, preferences, search,
};

#[derive(Clone, Copy, PartialEq)]
enum ProjectAction {
    Reveal,
    ExpandAll,
    CollapseAll,
    Refresh,
    Scratches,
    Close,
}

/// The entries that act on the project, at the top of the menu of its panel.
fn project_entries(ui: &mut Ui) -> Option<ProjectAction> {
    let mut action = None;
    for (item, label) in [
        (ProjectAction::ExpandAll, t!("sidebar.project.expand_all")),
        (
            ProjectAction::CollapseAll,
            t!("sidebar.project.collapse_all"),
        ),
        (ProjectAction::Refresh, t!("sidebar.project.refresh")),
        (ProjectAction::Scratches, t!("sidebar.project.go_scratches")),
        (ProjectAction::Close, t!("titlebar.project.close")),
    ] {
        if menu::item(ui, label).clicked() {
            action = Some(item);
            ui.close();
        }
    }
    menu::separator(ui);
    action
}

/// The file the tree marks: the one that failed to open while its card is shown, so the tree
/// does not keep pointing at the file that was open before, otherwise the one in the active tab.
pub(super) fn marked_file<'a>(
    problem: Option<&'a crate::open_problem::OpenProblem>,
    tabs: &'a [crate::Document],
    active: Option<usize>,
) -> Option<&'a Path> {
    problem
        .map(|problem| problem.path.as_path())
        .or_else(|| active.map(|index| tabs[index].relative.as_path()))
}

impl App {
    pub(crate) fn sidebar_header(&mut self, ui: &mut Ui, page: Sidebar, title: &str) {
        self.sidebar_header_with(ui, page, title, |_| {}, |_| {});
    }

    pub(crate) fn sidebar_header_with(
        &mut self,
        ui: &mut Ui,
        page: Sidebar,
        title: &str,
        extra: impl FnOnce(&mut Ui),
        entries: impl FnOnce(&mut Ui),
    ) {
        let mut search = false;
        PanelHeader::new(title)
            .inset(f32::from(theme::panel::SIDE))
            .show(ui, |ui| {
                self.panel_buttons_with(ui, page.into(), &t!("sidebar.hide"), entries);
                if page == Sidebar::Project {
                    let button = IconButton::new(MenuIcon::Search, t!("sidebar.search_project"));
                    search = ui.add(button).clicked();
                }
                extra(ui);
            });
        ui.add_space(8.0);
        if search {
            self.search.kind = search::Kind::Code;
            self.open_project_search(ui.ctx(), None);
        }
    }

    /// What a side panel shows, below a title of its own.
    pub(super) fn sidebar_page(&mut self, ui: &mut Ui, ctx: &Context, page: Sidebar) {
        ui.spacing_mut().item_spacing.y = 2.0;
        match page {
            Sidebar::Project => self.project_tree(ui, ctx),
            Sidebar::Git => self.git_panel(ui, ctx),
            Sidebar::Specs => self.specs_panel(ui, ctx),
            Sidebar::Scratches => self.scratch_panel(ui),
            Sidebar::Reviews => self.reviews_panel(ui, ctx),
            Sidebar::Databases => self.database_panel(ui, ctx),
        }
    }

    /// The title of the project's files, and what was picked in its menu or beside it.
    fn project_header(
        &mut self,
        ui: &mut Ui,
        open: bool,
        can_reveal: bool,
    ) -> Option<ProjectAction> {
        let mut command = None;
        let mut reveal = false;
        self.sidebar_header_with(
            ui,
            Sidebar::Project,
            &t!("sidebar.project.title"),
            |ui| {
                if open {
                    let button = IconButton::new(MenuIcon::Locate, t!("sidebar.project.reveal"));
                    reveal = ui.add(button.enabled(can_reveal)).clicked();
                }
            },
            |ui| {
                if open {
                    command = project_entries(ui);
                }
            },
        );
        if reveal {
            command = Some(ProjectAction::Reveal);
        }
        command
    }

    fn project_tree(&mut self, ui: &mut Ui, ctx: &Context) {
        let open = self.workspace.is_some();
        let can_reveal = self.workspace.as_ref().is_some_and(|workspace| {
            self.active.is_some_and(|index| {
                workspace
                    .files
                    .binary_search(&self.tabs[index].relative)
                    .is_ok()
            })
        });
        let command = self.project_header(ui, open, can_reveal);
        let busy = self.tree_job.is_some();
        let Some(workspace) = &self.workspace else {
            ui.add_space(8.0);
            if ui
                .add(ActionButton::secondary(t!("sidebar.project.open")))
                .clicked()
            {
                self.pick_project(ctx);
            }
            if !self.recent.is_empty() {
                ui.add_space(9.0);
                caption(ui, &t!("titlebar.project.recent"));
                for path in self.recent.clone() {
                    if ui
                        .add(ActionButton::quiet(name(&path)).toolbar())
                        .on_hover_text(path.display().to_string())
                        .clicked()
                    {
                        self.open_project(&path, ctx);
                    }
                }
            }
            return;
        };
        ui.add_space(4.0);
        let mut map = false;
        ui.horizontal_wrapped(|ui| {
            map = ui
                .add(ActionButton::secondary(t!("sidebar.project.map")).toolbar())
                .on_hover_text(t!("sidebar.project.map_tooltip"))
                .clicked();
        });
        let current = marked_file(self.open_problem.as_ref(), &self.tabs, self.active);
        let mut targets = Vec::new();
        self.tree_state.visible.clear();
        self.tree_state.open.clear();
        let tree = egui::ScrollArea::vertical()
            .id_salt(workspace.root())
            .auto_shrink(false)
            .show(ui, |ui| {
                match command {
                    Some(ProjectAction::ExpandAll) => {
                        workspace.tree.set_expanded(ui, Path::new(""), true);
                    }
                    Some(ProjectAction::CollapseAll) => {
                        workspace.tree.set_expanded(ui, Path::new(""), false);
                    }
                    _ => {}
                }
                let shown = workspace.tree.show(
                    ui,
                    TreeSelection {
                        current,
                        reveal: command == Some(ProjectAction::Reveal),
                        atlas: self.icon_atlas.as_ref(),
                        git: &self.git,
                        shortcuts: &self.shortcut_registry,
                    },
                    Path::new(""),
                    &mut targets,
                    &mut self.tree_state,
                );
                shown.or(Self::project_tree_background(
                    ui,
                    self.tree_state.clipboard.is_some(),
                    &self.shortcut_registry,
                ))
            });
        if workspace.indexing.is_some() || busy {
            // In a corner and not above the rows: they must not move under the pointer.
            let corner = tree.inner_rect.right_bottom() - egui::vec2(24.0, 24.0);
            let area = egui::Rect::from_min_size(corner, egui::Vec2::splat(16.0));
            egui::Spinner::new().paint_at(ui, area);
        }
        let action = tree.inner;
        tree_menu::drag_label(ctx);
        self.tree_state.area = Some(tree.inner_rect);
        self.drops.tree = Some((tree.inner_rect, targets));
        if command == Some(ProjectAction::Refresh)
            && let Some(workspace) = &mut self.workspace
        {
            workspace.refresh_forced(ctx, None);
        }
        if command == Some(ProjectAction::Scratches) {
            self.panels.show(Sidebar::Scratches);
        }
        if command == Some(ProjectAction::Close) {
            self.close_project();
            return;
        }
        if map {
            self.open_map();
        }
        match action {
            Some(TreeAction::Open(path)) => self.open_to_read(&path),
            Some(TreeAction::Search(folder)) => self.open_folder_search(ctx, folder),
            Some(TreeAction::Menu(action)) => self.tree_action(action, ctx),
            None => {}
        }
    }

    fn project_tree_background(
        ui: &mut Ui,
        can_paste: bool,
        shortcuts: &crate::shortcuts::Registry,
    ) -> Option<TreeAction> {
        // The empty space under the rows opens the menu of the project itself.
        let rest = ui.allocate_response(ui.available_size(), egui::Sense::click_and_drag());
        let root = Path::new("");
        let dropped = tree_menu::drag_and_drop(ui, &rest, None, Some(root));
        let menu = tree_menu::Target {
            path: root,
            directory: true,
            excluded: false,
            can_paste,
            shortcuts,
        };
        let mut chosen = None;
        menu::context(&rest).show(|ui| chosen = tree_menu::context_menu(ui, &menu));
        chosen.or(dropped).map(TreeAction::Menu)
    }

    fn scratch_panel(&mut self, ui: &mut Ui) {
        self.sidebar_header(ui, Sidebar::Scratches, &t!("sidebar.scratches.title"));
        let Some(workspace) = &self.workspace else {
            if open_project(ui) {
                self.pick_project(ui.ctx());
            }
            return;
        };
        let current = self.active.map(|index| self.tabs[index].relative.as_path());
        let style = TreeStyle {
            atlas: self.icon_atlas.as_ref(),
            depth: 0,
        };
        let paths = match fs::read_dir(workspace.root().join(".neruvik/scratches")) {
            Ok(entries) => entries
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .map(|entry| {
                    (
                        PathBuf::from(".neruvik/scratches").join(entry.file_name()),
                        entry.file_name().to_string_lossy().into_owned(),
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            // The first scratch makes the folder.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                EmptyState::failed(t!("sidebar.scratches.failed"))
                    .about(error.to_string())
                    .show(ui);
                return;
            }
        };
        let new = ActionButton::secondary(t!("sidebar.scratches.new")).icon(MenuIcon::Plus);
        if paths.is_empty() {
            let empty = EmptyState::new(MenuIcon::FilePlus, t!("sidebar.scratches.none"));
            let empty = empty.about(t!("sidebar.scratches.none.about"));
            self.scratch.open |= empty.action(new).show(ui);
            return;
        }
        self.scratch.open |= ui.add(new.toolbar()).clicked();
        ui.add_space(6.0);
        let open = egui::ScrollArea::vertical()
            .show(ui, |ui| {
                paths.into_iter().find_map(|(path, label)| {
                    style
                        .file(ui, &path, &label, current == Some(&path), None)
                        .clicked()
                        .then_some(path)
                })
            })
            .inner;
        if let Some(path) = open {
            self.open_tab(&path);
        }
    }

    /// The search of files and actions, in the place of its field in the title bar.
    pub(super) fn search_window(&mut self, ctx: &Context) {
        if !self.palette.open {
            return;
        }
        let screen = ctx.content_rect();
        let width = SEARCH_WIDTH.min(screen.width() - 16.0);
        let shown = egui::Area::new(egui::Id::unique("search_everywhere"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                screen.center().x - width / 2.0,
                screen.top() + 4.0,
            ))
            .show(ctx, |ui| {
                menu_list::frame(ui.style(), pal().accent)
                    .show(ui, |ui| {
                        ui.set_width(width - 2.0 * theme::menu::INSET);
                        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                        self.file_search(ui)
                    })
                    .inner
            });
        let outside = ctx.input(|input| {
            let at = input.pointer.interact_pos();
            input.pointer.any_pressed() && at.is_some_and(|at| !shown.response.rect.contains(at))
        });
        if let Some(item) = shown.inner {
            self.perform_search(item, ctx);
        } else if outside {
            self.palette.open = false;
        }
    }

    fn file_search(&mut self, ui: &mut Ui) -> Option<SearchItem> {
        if self.palette.query.starts_with('/') {
            // Reads .neruvik/prompts when the cached list is old.
            self.recipes();
        }
        let input = self.search_input(ui);
        if std::mem::take(&mut self.palette.focus) {
            input.request_focus();
        }
        if input.changed() {
            self.palette.index = 0;
        }
        let results = self.search_results();
        let enabled = input.has_focus() || input.lost_focus();
        let count = results.len();
        self.palette.index = self.palette.index.min(count.saturating_sub(1));
        let mut scroll = false;
        if enabled && count > 0 {
            scroll = ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    self.palette.index = (self.palette.index + 1) % count;
                    true
                } else if input.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    self.palette.index = (self.palette.index + count - 1) % count;
                    true
                } else {
                    false
                }
            });
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                return results.into_iter().nth(self.palette.index);
            }
        }
        menu::separator(ui);
        let open = self.search_rows(ui, results, scroll);
        menu::separator(ui);
        search_hints(ui);
        open
    }

    fn search_input(&mut self, ui: &mut Ui) -> egui::Response {
        let size = egui::vec2(ui.available_width(), 36.0);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let y = rect.center().y;
        let icon = Part::Icon(MenuIcon::Search, pal().accent);
        icon.paint(ui, rect.left() + 8.0, y);
        let key = "esc";
        menu_list::paint_key(ui, key, rect.right() - 6.0, y);
        let end = rect.right() - 6.0 - menu_list::key_width(ui, key) - 8.0;
        let field = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 32.0, y - 14.0),
            egui::pos2(end, y + 14.0),
        );
        let hint = t!("sidebar.palette.hint");
        menu_list::edit(ui, field, &mut self.palette.query, &hint)
    }

    /// The results, files before actions. Returns the one that was clicked.
    fn search_rows(
        &self,
        ui: &mut Ui,
        results: Vec<SearchItem>,
        scroll: bool,
    ) -> Option<SearchItem> {
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("palette-results")
            .max_height(380.0)
            .show(ui, |ui| {
                if results.is_empty() {
                    let indexing = self
                        .workspace
                        .as_ref()
                        .is_some_and(|workspace| workspace.indexing.is_some());
                    let message = if indexing {
                        t!("sidebar.palette.indexing")
                    } else {
                        t!("sidebar.palette.no_results")
                    };
                    ui.add_enabled_ui(false, |ui| Row::new(&message).show(ui));
                }
                let mut above = None;
                for (index, item) in results.into_iter().enumerate() {
                    let file = matches!(item, SearchItem::File(_));
                    if above != Some(file) {
                        above = Some(file);
                        menu::caption(
                            ui,
                            &if file {
                                t!("sidebar.palette.files")
                            } else {
                                t!("sidebar.palette.actions")
                            },
                        );
                    }
                    let selected = self.palette.index == index;
                    let (response, pressed) = search_row(ui, &item, selected);
                    if selected && scroll {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if pressed {
                        open = Some(item);
                    }
                }
            });
        open
    }

    /// Files whose path contains the query, name matches first, then search and actions.
    fn search_results(&self) -> Vec<SearchItem> {
        let query = self.palette.query.trim().to_lowercase();
        let files = self
            .workspace
            .as_ref()
            .map_or_default(|workspace| matching_files(&workspace.files, &query));
        let mut results: Vec<_> = files
            .into_iter()
            .map(|path| SearchItem::File(path.clone()))
            .collect();
        if self.workspace.is_some() {
            let typed = query.trim_start_matches('/');
            results.extend(
                self.recipe_library
                    .listed()
                    .iter()
                    .filter(|recipe| {
                        query.starts_with('/')
                            && (recipe.name.to_lowercase().starts_with(typed)
                                || recipe.title.to_lowercase().contains(typed))
                    })
                    .map(|recipe| SearchItem::Recipe(recipe.name.clone(), recipe.title.clone())),
            );
        }
        if self.workspace.is_some() && !query.is_empty() {
            results.push(SearchItem::SearchCode(self.palette.query.trim().to_owned()));
            results.push(SearchItem::SearchMeaning(
                self.palette.query.trim().to_owned(),
            ));
        }
        let actions = [
            SearchItem::OpenProject,
            SearchItem::NewScratch,
            SearchItem::Scratches,
            SearchItem::Plugins,
            SearchItem::Refresh,
            SearchItem::Save,
            SearchItem::ProjectMap,
            SearchItem::NewRecipe,
            SearchItem::CloseProject,
            SearchItem::Shelves,
            SearchItem::Tests,
            SearchItem::Debugger,
            SearchItem::Listen,
            SearchItem::Settings,
        ];
        results.extend(actions.into_iter().filter(|action| {
            action.available(self) && action.title().to_lowercase().contains(&query)
        }));
        results
    }

    pub(super) fn perform_search(&mut self, item: SearchItem, ctx: &Context) {
        self.palette.open = false;
        match item {
            SearchItem::File(path) => self.open_to_read(&path),
            SearchItem::OpenProject => self.pick_project(ctx),
            SearchItem::NewScratch => self.scratch.open = true,
            SearchItem::Scratches => self.panels.show(Sidebar::Scratches),
            SearchItem::Plugins => self.open_preferences(preferences::Page::Plugins),
            SearchItem::Refresh => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.refresh_forced(ctx, None);
                }
            }
            SearchItem::Save => self.save(ctx),
            SearchItem::CloseProject => self.close_project(),
            SearchItem::ProjectMap => self.open_map(),
            SearchItem::NewRecipe => self.new_recipe(),
            SearchItem::Recipe(name, _) => {
                self.prompt = format!("/{name} ");
                self.panels.show(crate::tool_windows::Panel::Agent);
                self.agent_activity = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("agent-prompt")));
            }
            SearchItem::Shelves => self.open_shelves(),
            SearchItem::Tests => self.show_panel(crate::Dock::Tests.into()),
            SearchItem::Debugger => self.show_panel(crate::Dock::Debug.into()),
            SearchItem::Listen => self.listen_for_programs(ctx),
            SearchItem::Settings => self.open_preferences(preferences::Page::Editor),
            SearchItem::SearchMeaning(query) => self.search_meaning(query, ctx),
            SearchItem::SearchCode(query) => self.open_project_search(ctx, Some(query)),
        }
    }
}

/// How wide the search is while it is open.
const SEARCH_WIDTH: f32 = 560.0;

fn search_row(ui: &mut Ui, item: &SearchItem, selected: bool) -> (egui::Response, bool) {
    let ink = if selected {
        pal().active_ink
    } else {
        pal().muted
    };
    let shortcut = item.shortcut().map(|keys| menu_list::keys(ui, keys));
    let (title, folder) = if let SearchItem::File(path) = item {
        let folder = path.parent().filter(|path| !path.as_os_str().is_empty());
        (name(path), folder.map(|path| path.display().to_string()))
    } else {
        (item.label(), None)
    };
    let mut row = Row::new(&title)
        .lead(Part::Icon(item.icon(), ink))
        .selected(selected);
    if let SearchItem::File(path) = item {
        row = row.about(path).strong().name(path.display().to_string());
    }
    if let Some(folder) = &folder {
        row = row.note(folder);
    }
    if let Some(shortcut) = &shortcut {
        row = row.end(shortcut);
    } else if selected {
        row = row.key("↵");
    }
    let (response, pressed) = row.show(ui);
    (response, pressed.is_some())
}

/// The keys that work in the search.
fn search_hints(ui: &mut Ui) {
    let hints = [
        t!("sidebar.palette.keys.choose"),
        t!("sidebar.palette.keys.open"),
        t!("sidebar.palette.keys.recipes"),
    ];
    let size = egui::vec2(ui.available_width(), crate::theme::row::DENSE);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut left = rect.left() + 10.0;
    for hint in hints {
        let hint = parts::plain(ui, &hint, crate::theme::text::CAPTION, pal().muted);
        parts::paint_text(ui, &hint, left, rect.center().y);
        left += hint.size().x + 16.0;
    }
}

/// The files whose path contains `query` (already lowercase), at most 100: names that
/// start with it first, then shallower paths.
fn matching_files<'a>(files: &'a [PathBuf], query: &str) -> Vec<&'a PathBuf> {
    let mut found: Vec<_> = files
        .iter()
        .filter(|path| path.to_string_lossy().to_lowercase().contains(query))
        .collect();
    found.sort_by_cached_key(|path| {
        (
            !name(path).to_lowercase().starts_with(query),
            path.components().count(),
        )
    });
    found.truncate(100);
    found
}

pub(super) enum SearchItem {
    File(PathBuf),
    OpenProject,
    NewScratch,
    Scratches,
    Plugins,
    Refresh,
    Save,
    CloseProject,
    ProjectMap,
    NewRecipe,
    /// A recipe by name and title, to call from the agent's prompt.
    Recipe(String, String),
    Shelves,
    Tests,
    Debugger,
    /// Waits for programs that somebody else starts.
    Listen,
    Settings,
    SearchCode(String),
    SearchMeaning(String),
}

impl SearchItem {
    fn title(&self) -> Cow<'static, str> {
        match self {
            Self::File(_) => t!("sidebar.action.open_file"),
            Self::OpenProject => t!("sidebar.project.open"),
            Self::NewScratch => t!("sidebar.scratches.new"),
            Self::Scratches => t!("sidebar.scratches.title"),
            Self::Plugins => t!("sidebar.action.plugins"),
            Self::Refresh => t!("sidebar.project.refresh"),
            Self::Save => t!("sidebar.action.save"),
            Self::CloseProject => t!("titlebar.project.close"),
            Self::ProjectMap => t!("sidebar.project.map"),
            Self::NewRecipe => t!("sidebar.action.new_recipe"),
            Self::Recipe(..) => t!("sidebar.action.recipe"),
            Self::Shelves => t!("sidebar.action.shelves"),
            Self::Tests => t!("sidebar.action.tests"),
            Self::Debugger => t!("sidebar.action.debugger"),
            Self::Listen => t!("debug_panel.listen.command"),
            Self::Settings => t!("rail.settings"),
            Self::SearchMeaning(_) => t!("sidebar.action.search_meaning"),
            Self::SearchCode(_) => t!("sidebar.action.search_code"),
        }
    }

    fn icon(&self) -> MenuIcon {
        match self {
            Self::File(_) => MenuIcon::OpenFile,
            Self::OpenProject => MenuIcon::Folder,
            Self::NewScratch => MenuIcon::FilePlus,
            Self::Scratches | Self::NewRecipe | Self::Settings => MenuIcon::Pencil,
            Self::Plugins => MenuIcon::Structure,
            Self::Refresh => MenuIcon::Refresh,
            Self::Save => MenuIcon::Check,
            Self::CloseProject => MenuIcon::X,
            Self::ProjectMap => MenuIcon::Directory,
            Self::Recipe(..) | Self::SearchMeaning(_) => MenuIcon::Agent,
            Self::Shelves => MenuIcon::Shelves,
            Self::Tests => MenuIcon::CircleCheck,
            Self::Debugger => MenuIcon::PlayInBackground,
            Self::Listen => MenuIcon::Bug,
            Self::SearchCode(_) => MenuIcon::Search,
        }
    }

    /// The keys that do the same without the search.
    fn shortcut(&self) -> Option<egui::KeyboardShortcut> {
        let command = egui::Modifiers::COMMAND;
        let shift = command | egui::Modifiers::SHIFT;
        let (modifiers, key) = match self {
            Self::Save => (command, Key::S),
            Self::Settings => (command, Key::Comma),
            Self::Shelves => (shift, Key::S),
            Self::SearchCode(_) => (shift, Key::F),
            _ => return None,
        };
        Some(egui::KeyboardShortcut::new(modifiers, key))
    }

    fn label(&self) -> String {
        match self {
            Self::SearchCode(query) => {
                t!("sidebar.action.search_code_for", query = query).into_owned()
            }
            Self::SearchMeaning(query) => {
                t!("sidebar.action.search_meaning_for", query = query).into_owned()
            }
            Self::Recipe(name, title) => {
                t!("sidebar.action.recipe_label", name = name, title = title).into_owned()
            }
            item => item.title().into_owned(),
        }
    }

    fn available(&self, app: &App) -> bool {
        match self {
            Self::File(_) | Self::OpenProject | Self::Settings => true,
            Self::NewScratch
            | Self::Scratches
            | Self::Plugins
            | Self::Refresh
            | Self::CloseProject
            | Self::ProjectMap
            | Self::NewRecipe
            | Self::Recipe(..)
            | Self::Shelves
            | Self::Tests
            | Self::Debugger
            | Self::SearchMeaning(_)
            | Self::SearchCode(_) => app.workspace.is_some(),
            Self::Save => app.active.is_some(),
            Self::Listen => {
                // Without an answer yet a plugin could have one.
                let known = &app.debugger.known;
                (known.is_new() || app.listener().is_some()) && !app.debugger.active()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    #[test]
    fn tree_actions_reach_nested_folders_and_scroll_to_the_active_file() {
        let mut tree = crate::Tree::default();
        let file = Path::new("src/deep/module.rs");
        tree.insert(file);
        tree.insert(Path::new("docs/guide/index.md"));
        tree.insert(Path::new("README.md"));
        let ctx = Context::default();
        let git = crate::git::Panel::default();
        let frame = |expanded: Option<bool>, reveal| {
            let mut rows = Vec::new();
            let mut state = tree_menu::TreeState::default();
            let mut viewport = egui::Rect::NOTHING;
            let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let scroll = egui::ScrollArea::vertical()
                        .max_height(75.0)
                        .animated(false)
                        .show(ui, |ui| {
                            if let Some(value) = expanded {
                                tree.set_expanded(ui, Path::new(""), value);
                            }
                            let shortcuts = crate::shortcuts::Registry::default();
                            let _ = tree.show(
                                ui,
                                TreeSelection {
                                    current: Some(file),
                                    reveal,
                                    atlas: None,
                                    git: &git,
                                    shortcuts: &shortcuts,
                                },
                                Path::new(""),
                                &mut rows,
                                &mut state,
                            );
                        });
                    viewport = scroll.inner_rect;
                });
            });
            (rows, viewport)
        };
        assert_eq!(frame(Some(true), false).0.len(), 7);
        assert_eq!(frame(None, false).0.len(), 7);
        assert_eq!(frame(Some(false), false).0.len(), 3);
        assert_eq!(frame(None, false).0.len(), 3);
        let _ = frame(None, true);
        let (rows, viewport) = frame(None, false);
        assert_eq!(rows.len(), 5);
        let (row, parent) = &rows[3];
        assert_eq!(parent, Path::new("src/deep"));
        assert!(viewport.contains(row.center()));
    }

    #[test]
    fn hovering_a_folder_exposes_search_without_toggling_it() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let folder = Path::new("src");
        let file = Path::new("src/deep/module.rs");
        fs::create_dir_all(project.path().join("src/deep"))?;
        fs::write(project.path().join(file), "fn example() {}")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(project.path(), &ctx);
        editor
            .workspace
            .as_mut()
            .expect("project open")
            .tree
            .insert(file);

        let frame = |editor: &mut App, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui_quiet(input, |ui| {
                editor.edge_panels(ui);
            })
        };
        let idle = frame(&mut editor, Vec::new());
        let project_name = name(project.path());
        assert!(!idle.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.text() == project_name)));
        let (_, targets) = editor.drops.tree.as_ref().expect("tree rows");
        let [(row, path)] = targets.as_slice() else {
            panic!("the folder starts collapsed");
        };
        assert_eq!(path, folder);
        let pointer = egui::pos2(row.right() - 14.5, row.center().y);
        let atlas = editor.icon_atlas.as_ref().expect("sidebar icons").id();
        let paints_search = |output: &egui::FullOutput| {
            output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Mesh(mesh)
                    if mesh.texture_id == atlas && mesh.calc_bounds().contains(pointer))
            })
        };
        assert!(!paints_search(&idle));
        let hovered = frame(&mut editor, vec![egui::Event::PointerMoved(pointer)]);
        assert!(paints_search(&hovered));
        for pressed in [true, false] {
            let _ = frame(
                &mut editor,
                vec![egui::Event::PointerButton {
                    pos: pointer,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert!(editor.search.open && editor.search.focus);
        assert_eq!(editor.search.scope, search::Scope::Directory(folder.into()));
        assert!(editor.active.is_none());
        assert_eq!(editor.drops.tree.as_ref().expect("tree rows").1.len(), 1);
        Ok(())
    }

    #[test]
    fn right_click_on_a_row_opens_the_menu_for_what_it_is() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::create_dir_all(project.path().join("src"))?;
        fs::write(project.path().join("src/main.rs"), "fn main() {}")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(project.path(), &ctx);
        let workspace = editor.workspace.as_mut().expect("project open");
        workspace.tree.insert(Path::new("src/main.rs"));
        let frame = |editor: &mut App, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui_quiet(input, |ui| {
                editor.edge_panels(ui);
            })
        };
        let labels = |output: &egui::FullOutput| -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        };
        let _ = frame(&mut editor, Vec::new());
        let (row, _) = editor.drops.tree.as_ref().expect("tree rows").1[0].clone();
        let at = egui::pos2(row.left() + 40.0, row.center().y);
        let mut last = frame(&mut editor, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            last = frame(
                &mut editor,
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        for _ in 0..3 {
            last = frame(&mut editor, Vec::new());
        }
        let shown = labels(&last);
        // The labels line up in one column, 28 points apart, and clear the icons.
        let at = |label: &str| -> egui::Pos2 {
            last.shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} not drawn"))
        };
        let cut = at(&t!("tree.menu.cut"));
        let copy = at(&t!("tree.menu.copy"));
        for other in [
            t!("tree.menu.new"),
            t!("tree.menu.copy_path"),
            t!("tree.menu.rename"),
            t!("tree.menu.delete"),
            t!("tree.menu.reload"),
        ] {
            assert!(
                (at(&other).x - cut.x).abs() < 1.0,
                "{other} is not in the label column"
            );
        }
        assert!(
            ((copy.y - cut.y) - theme::menu::ROW).abs() < 1.0,
            "rows are {} apart",
            copy.y - cut.y
        );
        for key in [
            t!("tree.menu.new"),
            t!("tree.menu.cut"),
            t!("tree.menu.copy"),
            t!("tree.menu.copy_path"),
            t!("tree.menu.paste"),
            t!("tree.menu.rename"),
            t!("tree.menu.delete"),
            t!("tree.menu.open_in"),
            t!("tree.menu.reload"),
            t!("tree.menu.mark_as"),
        ] {
            assert!(
                shown.iter().any(|text| *text == key),
                "{key} missing in {shown:?}"
            );
        }
        Ok(())
    }

    fn paths(found: &[&PathBuf]) -> Vec<String> {
        found
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn files_whose_name_starts_with_the_query_come_first() {
        let files: Vec<PathBuf> = [
            "src/ui/main_menu.rs",
            "docs/domain.md",
            "src/main.rs",
            "main.rs",
            "README.md",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_eq!(
            paths(&matching_files(&files, "main")),
            [
                "main.rs",
                "src/main.rs",
                "src/ui/main_menu.rs",
                "docs/domain.md"
            ]
        );
    }

    #[test]
    fn the_query_matches_anywhere_in_the_path_ignoring_case() {
        let files = [
            PathBuf::from("Src/UI/Sidebar.rs"),
            PathBuf::from("README.md"),
        ];
        assert_eq!(
            paths(&matching_files(&files, "ui/side")),
            ["Src/UI/Sidebar.rs"]
        );
        assert_eq!(matching_files(&files, "").len(), 2);
        assert_eq!(matching_files(&files, "missing"), Vec::<&PathBuf>::new());
    }

    #[test]
    fn at_most_a_hundred_files_are_listed() {
        let files: Vec<PathBuf> = (0..150)
            .map(|index| PathBuf::from(format!("src/file{index}.rs")))
            .collect();
        assert_eq!(matching_files(&files, "file").len(), 100);
    }
}
