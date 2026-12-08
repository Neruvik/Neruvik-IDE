use crate::chrome::{paint_clipped, paint_icon, search_field, TreeStyle};
use crate::{
    caption, chrome, fs, name, pal, preferences, runs, search, workspace, App, BTreeMap, Context,
    FontId, Frame, Key, Path, PathBuf, RichText, Sidebar, Stroke, Ui,
};

impl App {
    pub(crate) fn sidebar_header(&mut self, ui: &mut Ui, title: &str) {
        let mut search = false;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new(title).strong().size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::icon_button(ui, self.icon_atlas.as_ref(), 0, "Ukryj boczny panel", false)
                    .clicked()
                {
                    self.sidebar_open = false;
                }
                if self.sidebar == Sidebar::Project {
                    search = chrome::icon_button(
                        ui,
                        self.icon_atlas.as_ref(),
                        1,
                        "Szukaj w projekcie",
                        false,
                    )
                    .clicked();
                }
            });
        });
        if search {
            self.search.kind = search::Kind::Code;
            self.open_project_search(ui.ctx(), None);
        }
    }

    pub(crate) fn project_sidebar(&mut self, ctx: &Context) {
        egui::SidePanel::left("project")
            .default_width((ctx.screen_rect().width() * 0.174).clamp(224.0, 260.0))
            .width_range(212.0..=420.0)
            .frame(
                Frame::new()
                    .fill(pal().side)
                    .inner_margin(9.0)
                    .stroke(Stroke::new(1.0_f32, pal().line)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                match self.sidebar {
                    Sidebar::Project => self.project_tree(ui, ctx),
                    Sidebar::Git => self.git_panel(ui, ctx),
                    Sidebar::Specs => self.specs_panel(ui, ctx),
                    Sidebar::Plugins => self.plugin_panel(ui),
                    Sidebar::Scratches => self.scratch_panel(ui),
                    Sidebar::Http => self.http_panel(ui),
                    Sidebar::Reviews => self.reviews_panel(ui, ctx),
                    Sidebar::Databases => self.database_panel(ui, ctx),
                }
            });
    }

    fn project_tree(&mut self, ui: &mut Ui, ctx: &Context) {
        self.sidebar_header(ui, "Projekt");
        let Some(workspace) = &self.workspace else {
            ui.add_space(8.0);
            if ui.button("Otwórz projekt…").clicked() {
                self.pick_project(ctx);
            }
            if !self.recent.is_empty() {
                ui.add_space(9.0);
                caption(ui, "OSTATNIE PROJEKTY");
                for path in self.recent.clone() {
                    if ui
                        .button(name(&path))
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
        let (card, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::click());
        ui.painter().rect_filled(card, 8.0, pal().card);
        let label = name(workspace.root());
        let badge = label
            .chars()
            .next()
            .unwrap_or('K')
            .to_uppercase()
            .collect::<String>();
        let token = egui::Rect::from_center_size(
            egui::pos2(card.left() + 19.0, card.center().y),
            egui::vec2(20.0, 20.0),
        );
        ui.painter().rect_filled(token, 6.0, pal().active);
        ui.painter().text(
            token.center(),
            egui::Align2::CENTER_CENTER,
            badge,
            FontId::monospace(11.0),
            pal().accent,
        );
        paint_clipped(
            ui,
            card,
            37.0,
            &label,
            FontId::proportional(14.0),
            pal().ink,
        );
        let mut refresh = false;
        let mut close = false;
        response.context_menu(|ui| {
            if ui.button("Odśwież pliki").clicked() {
                refresh = true;
                ui.close_menu();
            }
            if ui.button("Przejdź do scratchy").clicked() {
                self.sidebar = Sidebar::Scratches;
                ui.close_menu();
            }
            if ui.button("Zamknij projekt").clicked() {
                close = true;
                ui.close_menu();
            }
        });
        ui.add_space(6.0);
        let mut map = false;
        let mut elastic = false;
        ui.horizontal_wrapped(|ui| {
            elastic = ui.button("Elasticsearch").clicked();
            map = ui
                .button("Mapa projektu")
                .on_hover_text("Opis modułów projektu przygotowany przez agenta")
                .clicked();
        });
        let current = self.active.map(|index| self.tabs[index].relative.as_path());
        let mut targets = Vec::new();
        let tree = egui::ScrollArea::vertical()
            .id_salt(workspace.root())
            .auto_shrink(false)
            .show(ui, |ui| {
                if workspace.indexing.is_some() {
                    ui.spinner();
                }
                workspace.tree.show(
                    ui,
                    current,
                    Path::new(""),
                    self.icon_atlas.as_ref(),
                    &self.git,
                    &mut targets,
                )
            });
        let open = tree.inner;
        self.drops.tree = Some((tree.inner_rect, targets));
        if refresh {
            if let Some(workspace) = &mut self.workspace {
                workspace.refresh(ctx);
            }
        }
        if close {
            self.close_project();
            return;
        }
        if elastic {
            self.open_elastic_workspace(ctx);
        }
        if map {
            self.open_map();
        }
        if let Some(path) = open {
            self.open_tab(&path);
        }
    }

    fn scratch_panel(&mut self, ui: &mut Ui) {
        self.sidebar_header(ui, "Scratche");
        if self.workspace.is_some() && ui.button("Nowy scratch…").clicked() {
            self.scratch.open = true;
        }
        let Some(workspace) = &self.workspace else {
            ui.label("Otwórz projekt, aby utworzyć scratch.");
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
            Err(error) => {
                ui.label(error.to_string());
                return;
            }
        };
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

    pub(super) fn file_search(&mut self, ui: &mut Ui) -> Option<SearchItem> {
        if self.palette.query.starts_with('/') {
            // Reads .neruvik/prompts when the cached list is old.
            self.recipes();
        }
        let atlas = self.icon_atlas.as_ref();
        let input = search_field(
            ui,
            atlas,
            egui::TextEdit::singleline(&mut self.palette.query)
                .hint_text("Szukaj pliku lub akcji…")
                .font(FontId::proportional(14.0)),
            egui::vec2(f32::INFINITY, 38.0),
        );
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
        ui.separator();
        let selected = self.palette.index;
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("palette-results")
            .max_height(380.0)
            .show(ui, |ui| {
                if results.is_empty() {
                    let message = if self
                        .workspace
                        .as_ref()
                        .is_some_and(|workspace| workspace.indexing.is_some())
                    {
                        "Indeksowanie plików…"
                    } else {
                        "Brak wyników"
                    };
                    ui.label(RichText::new(message).color(pal().muted));
                }
                let style = TreeStyle { atlas, depth: 0 };
                for (index, item) in results.into_iter().enumerate() {
                    let response = match &item {
                        SearchItem::File(path) => style.file(
                            ui,
                            path,
                            &path.display().to_string(),
                            selected == index,
                            None,
                        ),
                        action => TreeStyle::row(ui, selected == index, &action.label()).1,
                    };
                    if !matches!(&item, SearchItem::File(_)) {
                        paint_icon(
                            ui,
                            atlas,
                            9,
                            egui::pos2(response.rect.left() + 17.0, response.rect.center().y),
                            13.0,
                            pal().muted,
                        );
                        paint_clipped(
                            ui,
                            response.rect,
                            34.0,
                            &item.label(),
                            FontId::proportional(13.0),
                            pal().ink,
                        );
                    }
                    if selected == index && scroll {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if response.clicked() {
                        open = Some(item);
                    }
                }
            });
        open
    }

    /// Files whose path contains the query, name matches first, then search and actions.
    fn search_results(&self) -> Vec<SearchItem> {
        let query = self.palette.query.trim().to_lowercase();
        let mut files: Vec<_> = self.workspace.as_ref().map_or_default(|workspace| {
            workspace
                .files
                .iter()
                .filter(|path| path.to_string_lossy().to_lowercase().contains(&query))
                .collect()
        });
        files.sort_by_cached_key(|path| {
            (
                !name(path).to_lowercase().starts_with(&query),
                path.components().count(),
            )
        });
        let mut results: Vec<_> = files
            .into_iter()
            .take(100)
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
                            && (recipe.name.starts_with(typed)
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
            SearchItem::File(path) => self.open_tab(&path),
            SearchItem::OpenProject => self.pick_project(ctx),
            SearchItem::NewScratch => self.scratch.open = true,
            SearchItem::Scratches | SearchItem::Plugins => {
                self.sidebar = if matches!(item, SearchItem::Plugins) {
                    Sidebar::Plugins
                } else {
                    Sidebar::Scratches
                };
                self.sidebar_open = true;
            }
            SearchItem::Refresh => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.refresh(ctx);
                }
            }
            SearchItem::Save => self.save(ctx),
            SearchItem::CloseProject => self.close_project(),
            SearchItem::ProjectMap => self.open_map(),
            SearchItem::NewRecipe => self.new_recipe(),
            SearchItem::Recipe(name, _) => {
                self.prompt = format!("/{name} ");
                self.agent = true;
                self.agent_activity = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("agent-prompt")));
            }
            SearchItem::Shelves => self.open_shelves(),
            SearchItem::Settings => self.open_preferences(preferences::Page::Editor),
            SearchItem::SearchMeaning(query) => self.search_meaning(query, ctx),
            SearchItem::SearchCode(query) => self.open_project_search(ctx, Some(query)),
        }
    }

    fn plugin_panel(&mut self, ui: &mut Ui) {
        self.sidebar_header(ui, "Wtyczki");
        let Some(workspace) = &mut self.workspace else {
            ui.label("Otwórz katalog projektu.");
            return;
        };
        if !workspace.settings.language_servers.is_empty()
            && ui
                .checkbox(
                    &mut self.custom_lsp,
                    "Zezwól na polecenia LSP z tego projektu",
                )
                .changed()
        {
            self.clients.clear();
            self.failed_servers.clear();
            self.server_crashes.clear();
            self.diagnostics.clear();
            self.diagnostics_from.clear();
            self.requests.clear();
            self.queued = None;
        }
        let mut changed = false;
        for (plugin, _) in &workspace.plugins {
            let mut enabled = !workspace
                .settings
                .disabled_plugins
                .iter()
                .any(|id| id == plugin.id);
            if ui.checkbox(&mut enabled, plugin.name).changed() {
                if enabled {
                    workspace
                        .settings
                        .disabled_plugins
                        .retain(|id| id != plugin.id);
                } else {
                    workspace.settings.disabled_plugins.push(plugin.id.into());
                }
                changed = true;
            }
        }
        if workspace.plugins.is_empty() {
            ui.label("Nie wykryto Symfony ani Vercube.");
        }
        if changed {
            if let Err(error) = workspace::write_json(
                &workspace.root().join(".neruvik/config.json"),
                &workspace.settings,
            ) {
                self.status = error.to_string();
            }
            workspace.runs =
                runs::configurations(workspace.root(), &workspace.plugins, &workspace.settings);
            self.task = 0;
        }
    }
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
    Settings,
    SearchCode(String),
    SearchMeaning(String),
}

impl SearchItem {
    fn title(&self) -> &'static str {
        match self {
            Self::File(_) => "Otwórz plik",
            Self::OpenProject => "Otwórz projekt…",
            Self::NewScratch => "Nowy scratch…",
            Self::Scratches => "Scratche",
            Self::Plugins => "Wtyczki projektu",
            Self::Refresh => "Odśwież pliki",
            Self::Save => "Zapisz aktywny plik",
            Self::CloseProject => "Zamknij projekt",
            Self::ProjectMap => "Mapa projektu",
            Self::NewRecipe => "Nowy przepis agenta…",
            Self::Recipe(..) => "Przepis agenta",
            Self::Shelves => "Półki: odłóż lub przywróć otwarte pliki",
            Self::Settings => "Ustawienia",
            Self::SearchMeaning(_) => "Szukaj po znaczeniu",
            Self::SearchCode(_) => "Szukaj w kodzie",
        }
    }

    fn label(&self) -> String {
        match self {
            Self::SearchCode(query) => format!("Szukaj w kodzie „{query}”"),
            Self::SearchMeaning(query) => format!("Szukaj po znaczeniu „{query}” (agent)"),
            Self::Recipe(name, title) => format!("/{name} · {title} (przepis agenta)"),
            item => item.title().into(),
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
            | Self::SearchMeaning(_)
            | Self::SearchCode(_) => app.workspace.is_some(),
            Self::Save => app.active.is_some(),
        }
    }
}
