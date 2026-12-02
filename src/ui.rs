use super::{
    agent, byte_at, caption, chrome, file_badge, fs, git, language, make, name, pal, panel,
    preferences, proposal, runs, tools, welcome, workspace, App, Attachment, BTreeMap, CCursor,
    CCursorRange, Color32, Context, Dock, Duration, FontId, Frame, HighlightLines, Instant, Key,
    LayoutJob, LinesWithEndings, Location, Operation, Path, PathBuf, RichText, Sidebar, Stream,
    Stroke, SyntaxSet, TextFormat, Ui, Value, Workspace,
};

impl App {
    pub(super) fn titlebar(&mut self, ctx: &Context) {
        egui::TopBottomPanel::top("title")
            .exact_height(53.0)
            .frame(panel(pal().chrome))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(6.0);
                    chrome::window_buttons(ui, ctx);
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::vec2(23.0, 23.0)));
                    }
                    ui.label(RichText::new("Kern").strong().size(17.0));
                    ui.label(RichText::new("IDE").size(11.0).color(pal().muted));
                    ui.separator();
                    ui.menu_button(
                        self.workspace
                            .as_ref()
                            .map_or_else(|| "Projekt".into(), |w| name(w.root())),
                        |ui| {
                            if ui.button("Otwórz katalog…").clicked() {
                                ui.close_menu();
                                self.pick_project(ctx);
                            }
                            if ui.button("Zamknij projekt").clicked() {
                                ui.close_menu();
                                self.close_project();
                            }
                            if !self.recent.is_empty() {
                                ui.separator();
                                caption(ui, "OSTATNIE PROJEKTY");
                            }
                            for path in self.recent.clone() {
                                if ui.button(welcome::display_path(&path)).clicked() {
                                    ui.close_menu();
                                    self.open_project(&path, ctx);
                                }
                            }
                        },
                    );
                    let width = 358.0_f32.min((ctx.screen_rect().width() * 0.30).max(170.0));
                    let gap =
                        ((ctx.screen_rect().width() - width) / 2.0 - ui.cursor().left()).max(0.0);
                    if gap > 0.0 {
                        let (_, drag) = ui.allocate_exact_size(
                            egui::vec2(gap, 33.0),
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
                    }
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, 33.0), egui::Sense::click());
                    let hover = if response.hovered() { pal().side } else { pal().base };
                    ui.painter().rect(
                        rect,
                        11.0,
                        hover,
                        Stroke::new(1.0_f32, pal().line),
                        egui::StrokeKind::Inside,
                    );
                    paint_icon(
                        ui,
                        self.icon_atlas.as_ref(),
                        1,
                        egui::pos2(rect.left() + 19.0, rect.center().y),
                        14.0,
                        pal().muted,
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 36.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Szukaj wszędzie",
                        FontId::proportional(13.0),
                        pal().muted,
                    );
                    ui.painter().text(
                        egui::pos2(rect.right() - 12.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        if cfg!(target_os = "macos") {
                            "⌘ K"
                        } else {
                            "Ctrl K"
                        },
                        FontId::proportional(11.0),
                        pal().muted,
                    );
                    if response.clicked() {
                        self.palette = true;
                        self.palette_focus = true;
                    }
                    let mut action = None;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        chrome::windows_controls(ui, ctx);
                        if chrome::icon_button(ui, self.icon_atlas.as_ref(), 7, "Agent", self.agent)
                            .clicked()
                        {
                            self.agent = !self.agent;
                        }
                        let Some(workspace) = &self.workspace else {
                            return;
                        };
                        if chrome::shelf_button(ui, "Półki (⌘/Ctrl+Shift+S)").clicked() {
                            action = Some(TopAction::Shelves);
                        }
                        if chrome::settings_button(ui, "Edytuj konfiguracje uruchamiania").clicked()
                        {
                            action = Some(TopAction::EditRuns);
                        }
                        if self.execution.active.is_some() {
                            if chrome::stop_button(ui, "Zatrzymaj").clicked() {
                                action = Some(TopAction::Stop);
                            }
                        } else if chrome::run_button(
                            ui,
                            "Uruchom konfigurację (Shift+F10)",
                            workspace.runs.get(self.task).is_some(),
                        )
                        .clicked()
                        {
                            action = Some(TopAction::Run);
                        }
                        let selected = workspace
                            .runs
                            .get(self.task)
                            .map_or("Brak konfiguracji", |config| config.name.as_str());
                        chrome::picker(ui, "run-configuration", 160.0, selected, None, |ui| {
                            for (index, config) in workspace.runs.iter().enumerate() {
                                if ui
                                    .selectable_label(self.task == index, &config.name)
                                    .clicked()
                                {
                                    action = Some(TopAction::Select(index));
                                }
                            }
                            if !workspace.runs.is_empty() {
                                ui.separator();
                                if ui
                                    .selectable_label(false, "Uruchom i napraw (agent)")
                                    .on_hover_text("Przy błędzie agent poprawia kod i Kern uruchamia ponownie, do 3 prób")
                                    .clicked()
                                {
                                    action = Some(TopAction::RunAndFix);
                                }
                            }
                            if ui.selectable_label(false, "Edytuj konfiguracje…").clicked() {
                                action = Some(TopAction::EditRuns);
                            }
                        })
                        .on_hover_text("Konfiguracja uruchomienia");
                        ui.add_space(4.0);
                        let names = workspace.settings.environment_names();
                        chrome::picker(
                            ui,
                            "environment",
                            104.0,
                            &self.environment,
                            Some(environment_color(&self.environment, &names)),
                            |ui| {
                                for name in &names {
                                    let row = ui.selectable_label(
                                        &self.environment == name,
                                        format!("     {name}"),
                                    );
                                    ui.painter().circle_filled(
                                        egui::pos2(row.rect.left() + 9.0, row.rect.center().y),
                                        3.5,
                                        environment_color(name, &names),
                                    );
                                    if row.clicked() {
                                        action = Some(TopAction::Environment(name.clone()));
                                    }
                                }
                            },
                        )
                        .on_hover_text("Środowisko projektu (zmienne dla zadań i terminala)");
                    });
                    match action {
                        Some(TopAction::Run) => self.run_task(ctx),
                        Some(TopAction::Stop) => self.execution.stop(),
                        Some(TopAction::Select(index)) => {
                            self.task = index;
                            self.persist_session();
                        }
                        Some(TopAction::Environment(name)) => {
                            self.environment = name;
                            self.persist_session();
                        }
                        Some(TopAction::EditRuns) => self.open_run_editor(),
                        Some(TopAction::Shelves) => self.open_shelves(),
                        Some(TopAction::RunAndFix) => self.fix_current_run(true, ctx),
                        None => {}
                    }
                });
            });
    }

    pub(super) fn statusbar(&mut self, ctx: &Context) {
        let mut action = None;
        egui::TopBottomPanel::bottom("status")
            .exact_height(31.0)
            .frame(panel(pal().chrome).inner_margin(egui::Margin::symmetric(8, 0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let atlas = self.icon_atlas.as_ref();
                    if let Some(workspace) = &self.workspace {
                        let (icon, label, hint) = workspace.branch.as_ref().map_or_else(
                            || (8, name(workspace.root()), "Pokaż projekt"),
                            |branch| (2, branch.clone(), "Otwórz Git"),
                        );
                        if status_item(ui, atlas, Some(icon), &label)
                            .on_hover_text(hint)
                            .clicked()
                        {
                            action = Some(if workspace.branch.is_some() {
                                StatusAction::Git
                            } else {
                                StatusAction::Project
                            });
                        }
                        status_separator(ui);
                    }
                    let (errors, warnings) = self.problem_counts();
                    if problem_counts(ui, atlas, errors, warnings)
                        .on_hover_text("Pokaż problemy")
                        .clicked()
                    {
                        action = Some(StatusAction::Problems);
                    }
                    if !self.status.is_empty() {
                        status_separator(ui);
                        status_text(ui, &self.status);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let platform = platform_name();
                        if self.workspace.is_some() {
                            if status_item(ui, atlas, None, platform)
                                .on_hover_text("Ustawienia projektu")
                                .clicked()
                            {
                                action = Some(StatusAction::Settings);
                            }
                        } else {
                            status_text(ui, platform);
                        }
                        if let Some(tab) = self.active.map(|index| &self.tabs[index]) {
                            status_separator(ui);
                            let position = language::position(&tab.text, tab.cursor);
                            status_text(ui, &self.language_label(&tab.relative));
                            status_text(ui, if tab.crlf { "CRLF" } else { "LF" });
                            status_text(ui, "UTF-8");
                            status_text(
                                ui,
                                &format!("{}:{}", position.line + 1, position.character + 1),
                            );
                        }
                    });
                });
            });
        match action {
            Some(StatusAction::Git) => {
                self.sidebar = Sidebar::Git;
                self.sidebar_open = true;
                self.git.wanted = true;
            }
            Some(StatusAction::Project) => {
                self.sidebar = Sidebar::Project;
                self.sidebar_open = true;
            }
            Some(StatusAction::Problems) => self.dock = Some(Dock::Problems),
            Some(StatusAction::Settings) => self.open_preferences(preferences::Page::Project),
            None => {}
        }
    }

    fn problem_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);
        for diagnostic in self.diagnostics.values().flatten() {
            match diagnostic["severity"].as_u64() {
                Some(1) | None => counts.0 += 1,
                Some(2) => counts.1 += 1,
                _ => {}
            }
        }
        counts
    }

    pub(super) fn rail(&mut self, ctx: &Context) {
        let mut clicked = None;
        let changes = self.git.count() > 0;
        egui::SidePanel::left("rail")
            .exact_width(77.0)
            .resizable(false)
            .frame(panel(pal().rail))
            .show(ctx, |ui| {
                let atlas = self.icon_atlas.as_ref();
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    if rail_button(ui, atlas, None, "Ustawienia", false, false) {
                        clicked = Some(RailAction::Settings);
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        let sidebar = |page| self.sidebar_open && self.sidebar == page;
                        let groups: [&[(RailAction, usize, &str, bool)]; 3] = [
                            &[
                                (
                                    RailAction::Side(Sidebar::Project),
                                    0,
                                    "Projekt",
                                    sidebar(Sidebar::Project),
                                ),
                                (RailAction::Search, 1, "Szukaj", self.search.open),
                                (
                                    RailAction::Side(Sidebar::Git),
                                    2,
                                    "Git",
                                    sidebar(Sidebar::Git),
                                ),
                                (
                                    RailAction::Side(Sidebar::Reviews),
                                    6,
                                    "PR",
                                    sidebar(Sidebar::Reviews),
                                ),
                                (
                                    RailAction::Side(Sidebar::Specs),
                                    7,
                                    "Zadania",
                                    sidebar(Sidebar::Specs),
                                ),
                            ],
                            &[
                                (
                                    RailAction::Elastic,
                                    3,
                                    "Elastic",
                                    self.tool == Some(tools::Tool::Elasticsearch),
                                ),
                                (
                                    RailAction::Side(Sidebar::Databases),
                                    8,
                                    "Bazy",
                                    sidebar(Sidebar::Databases),
                                ),
                                (
                                    RailAction::Side(Sidebar::Http),
                                    5,
                                    "HTTP",
                                    sidebar(Sidebar::Http),
                                ),
                            ],
                            &[(
                                RailAction::Terminal,
                                4,
                                "Terminal",
                                self.dock == Some(Dock::Process(Stream::Terminal)),
                            )],
                        ];
                        for (group, buttons) in groups.into_iter().enumerate() {
                            if group > 0 {
                                rail_separator(ui);
                            }
                            for &(action, icon, label, selected) in buttons {
                                let dot = action == RailAction::Side(Sidebar::Git) && changes;
                                if rail_button(ui, atlas, Some(icon), label, selected, dot) {
                                    clicked = Some(action);
                                }
                            }
                        }
                    });
                });
            });
        match clicked {
            Some(RailAction::Side(page)) => {
                self.sidebar_open = !self.sidebar_open || self.sidebar != page;
                self.sidebar = page;
                self.git.wanted |= page == Sidebar::Git;
            }
            Some(RailAction::Elastic) => self.open_elastic_workspace(ctx),
            Some(RailAction::Search) => {
                if self.search.open {
                    self.search.open = false;
                } else {
                    self.search.files = false;
                    self.open_project_search(ctx, None);
                }
            }
            Some(RailAction::Terminal) => {
                let terminal = Dock::Process(Stream::Terminal);
                self.dock = (self.dock != Some(terminal)).then_some(terminal);
                self.shell_focus = self.dock.is_some();
            }
            Some(RailAction::Settings) => self.open_preferences(preferences::Page::Editor),
            None => {}
        }
    }

    pub(super) fn sidebar_header(&mut self, ui: &mut Ui, title: &str) {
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
            self.search.files = false;
            self.open_project_search(ui.ctx(), None);
        }
    }

    pub(super) fn project_sidebar(&mut self, ctx: &Context) {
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
        let open = egui::ScrollArea::vertical()
            .id_salt(workspace.root())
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
                )
            })
            .inner;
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
            self.scratch_dialog = true;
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
        let paths = match fs::read_dir(workspace.root().join(".kern/scratches")) {
            Ok(entries) => entries
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .map(|entry| {
                    (
                        PathBuf::from(".kern/scratches").join(entry.file_name()),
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

    fn file_search(&mut self, ui: &mut Ui) -> Option<SearchItem> {
        let atlas = self.icon_atlas.as_ref();
        let input = ui
            .horizontal(|ui| {
                paint_small_icon(ui, atlas, 1);
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Szukaj pliku lub akcji…")
                        .frame(false)
                        .desired_width(f32::INFINITY)
                        .font(FontId::proportional(14.0)),
                )
            })
            .inner;
        if std::mem::take(&mut self.palette_focus) {
            input.request_focus();
        }
        if input.changed() {
            self.search_index = 0;
        }
        let query = self.query.trim().to_lowercase();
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
        if self.workspace.is_some() && !query.is_empty() {
            results.push(SearchItem::SearchCode(self.query.trim().to_owned()));
            results.push(SearchItem::SearchMeaning(self.query.trim().to_owned()));
        }
        let actions = [
            SearchItem::OpenProject,
            SearchItem::NewScratch,
            SearchItem::Scratches,
            SearchItem::Plugins,
            SearchItem::Refresh,
            SearchItem::Save,
            SearchItem::ProjectMap,
            SearchItem::CloseProject,
            SearchItem::Shelves,
            SearchItem::Settings,
        ];
        for action in actions {
            if action.available(self) && action.title().to_lowercase().contains(&query) {
                results.push(action);
            }
        }
        let enabled = input.has_focus() || input.lost_focus();
        let count = results.len();
        self.search_index = self.search_index.min(count.saturating_sub(1));
        let mut scroll = false;
        if enabled && count > 0 {
            scroll = ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    self.search_index = (self.search_index + 1) % count;
                    true
                } else if input.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    self.search_index = (self.search_index + count - 1) % count;
                    true
                } else {
                    false
                }
            });
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                return results.into_iter().nth(self.search_index);
            }
        }
        ui.separator();
        let selected = self.search_index;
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

    fn perform_search(&mut self, item: SearchItem, ctx: &Context) {
        self.palette = false;
        match item {
            SearchItem::File(path) => self.open_tab(&path),
            SearchItem::OpenProject => self.pick_project(ctx),
            SearchItem::NewScratch => self.scratch_dialog = true,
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
            SearchItem::Save => self.save(),
            SearchItem::CloseProject => self.close_project(),
            SearchItem::ProjectMap => self.open_map(),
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
            self.diagnostics.clear();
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
                &workspace.root().join(".kern/config.json"),
                &workspace.settings,
            ) {
                self.status = error.to_string();
            }
            workspace.runs =
                runs::configurations(workspace.root(), &workspace.plugins, &workspace.settings);
            self.task = 0;
        }
    }

    pub(super) fn agent_panel(&mut self, ctx: &Context) {
        egui::SidePanel::right("agent")
            .default_width((ctx.screen_rect().width() * 0.234).clamp(292.0, 360.0))
            .width_range(285.0..=550.0)
            .frame(
                Frame::new()
                    .fill(pal().agent)
                    .stroke(Stroke::new(1.0_f32, pal().line)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let header = Frame::new()
                    .inner_margin(egui::Margin::symmetric(15, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (icon, _) = ui
                                .allocate_exact_size(egui::vec2(27.0, 27.0), egui::Sense::hover());
                            ui.painter().rect_filled(icon, 11.0, pal().active);
                            paint_icon(
                                ui,
                                self.icon_atlas.as_ref(),
                                7,
                                icon.center(),
                                16.0,
                                pal().accent,
                            );
                            ui.label(RichText::new("Agent").strong().size(15.0));
                            ui.add_space(6.0);
                            self.agent_picker(ui);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if chrome::icon_button(
                                        ui,
                                        self.icon_atlas.as_ref(),
                                        11,
                                        "Ukryj panel Agenta",
                                        false,
                                    )
                                    .clicked()
                                    {
                                        self.agent = false;
                                    }
                                    if chrome::icon_button(
                                        ui,
                                        self.icon_atlas.as_ref(),
                                        9,
                                        "Nowa rozmowa",
                                        false,
                                    )
                                    .clicked()
                                    {
                                        self.agent_session += 1;
                                        self.agent_chips.clear();
                                        self.attachment = None;
                                        self.agent_activity = false;
                                    }
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if chrome::tab(ui, None, None, "Rozmowa", !self.agent_activity, None)
                                .clicked()
                            {
                                self.agent_activity = false;
                            }
                            if chrome::tab(ui, None, None, "Aktywność", self.agent_activity, None)
                                .clicked()
                            {
                                self.agent_activity = true;
                            }
                        });
                    });
                chrome::bottom_border(ui, header.response.rect, pal().line);
                if !self.agent_activity {
                    self.agent_composer(ui, ctx);
                }
                Frame::new().inner_margin(14.0).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(if self.agent_activity {
                            "agent-activity"
                        } else {
                            "agent-chat"
                        })
                        .stick_to_bottom(!self.agent_activity)
                        .show(ui, |ui| {
                            if self.agent_activity {
                                if self.agent_turns.is_empty() {
                                    ui.label(RichText::new("Brak uruchomień agenta.").color(pal().muted));
                                }
                                for turn in self.agent_turns.iter().rev() {
                                    ui.label(RichText::new(&turn.prompt).strong());
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            turn.engine,
                                            match turn.access {
                                                agent::Access::Edit => "zmienia pliki",
                                                agent::Access::Execute => "zmienia pliki i uruchamia build",
                                                agent::Access::Read => "tylko odczyt",
                                            }
                                        ))
                                        .size(11.5)
                                        .color(pal().muted),
                                    );
                                    ui.label(
                                        RichText::new(turn.result.as_deref().map_or(
                                            "W trakcie",
                                            |status| {
                                                if status.ends_with(": 0") {
                                                    "Zakończono"
                                                } else {
                                                    status
                                                }
                                            },
                                        ))
                                        .color(pal().muted),
                                    );
                                    if let Some(path) = &turn.attachment {
                                        ui.label(
                                            RichText::new(path.display().to_string())
                                                .monospace()
                                                .small(),
                                        );
                                    }
                                    ui.add_space(12.0);
                                }
                            } else {
                                let session = self.agent_session;
                                if self.agent_turns.iter().all(|turn| turn.session != session)
                                    && self.proposal.is_none()
                                {
                                    ui.add_space(7.0);
                                    ui.label(
                                        RichText::new(
                                            "Zapytaj o kod, rozpisz plan albo poproś o propozycję zmiany. Kolejne pytania w tej rozmowie pamiętają poprzednie.",
                                        )
                                        .color(pal().muted),
                                    );
                                }
                                for turn in self
                                    .agent_turns
                                    .iter()
                                    .filter(|turn| turn.session == session)
                                {
                                    let proposal = matches!(turn.purpose, agent::Purpose::Propose(_));
                                    ui.add_space(7.0);
                                    Frame::new()
                                        .fill(pal().card)
                                        .corner_radius(10.0)
                                        .stroke(Stroke::new(1.0_f32, pal().line))
                                        .inner_margin(10.0)
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(&turn.prompt)
                                                    .selectable(true)
                                                    .wrap(),
                                            );
                                        });
                                    ui.add_space(15.0);
                                    ui.label(RichText::new(turn.engine).strong());
                                    ui.add_space(5.0);
                                    if !turn.steps.is_empty() {
                                        let running = turn.result.is_none();
                                        let shown = if running {
                                            &turn.steps[turn.steps.len().saturating_sub(6)..]
                                        } else {
                                            &turn.steps[..]
                                        };
                                        let id = ui.make_persistent_id(("agent-steps", turn.prompt.as_str(), turn.steps.len().min(1)));
                                        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, running)
                                            .show_header(ui, |ui| {
                                                ui.label(RichText::new(format!("Kroki · {}", turn.steps.len())).size(12.0).color(pal().muted));
                                            })
                                            .body(|ui| {
                                                for step in shown {
                                                    ui.add(egui::Label::new(RichText::new(step).monospace().size(11.5).color(pal().muted)).truncate());
                                                }
                                            });
                                        ui.add_space(5.0);
                                    }
                                    if proposal && turn.result.is_none() {
                                        ui.label(
                                            RichText::new("Przygotowuje propozycję zmiany…")
                                                .color(pal().muted),
                                        );
                                    } else if proposal {
                                    } else if !turn.answer.is_empty() {
                                        ui.add(
                                            egui::Label::new(turn.answer.trim())
                                                .selectable(true)
                                                .wrap(),
                                        );
                                    }
                                    if turn.result.is_none() {
                                        ui.spinner();
                                    }
                                    if let Some(status) = turn
                                        .result
                                        .as_deref()
                                        .filter(|status| !status.ends_with(": 0"))
                                    {
                                        ui.label(RichText::new(status).color(pal().amber));
                                        if turn.answer.contains("Not logged in") {
                                            ui.label(
                                                RichText::new(if turn.engine == "Codex" {
                                                    "Codex nie jest zalogowany. Otwórz terminal, uruchom „codex login”, potem wyślij pytanie jeszcze raz.".to_owned()
                                                } else {
                                                    format!("{} nie jest zalogowany. Otwórz terminal, uruchom „claude” i wpisz /login, potem wyślij pytanie jeszcze raz.", turn.engine)
                                                })
                                                .size(12.0)
                                                .color(pal().muted),
                                            );
                                        }
                                    }
                                    ui.add_space(14.0);
                                }
                                self.work_card(ui);
                                self.proposal_card(ui, ctx);
                            }
                        });
                });
            });
    }

    fn agent_composer(&mut self, ui: &mut Ui, ctx: &Context) {
        egui::TopBottomPanel::bottom("agent-input")
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                Frame::new()
                    .fill(pal().card)
                    .corner_radius(14.0)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(9.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        if let Some(attachment) = &self.attachment {
                            let summary = format!(
                                "{} · {}–{}",
                                name(&attachment.path),
                                attachment.first_line,
                                attachment.last_line
                            );
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(summary).color(pal().accent).size(12.0));
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Odłącz fragment")
                                    .clicked()
                                {
                                    self.attachment = None;
                                }
                            });
                        }
                        let mut remove = None;
                        if !self.agent_chips.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for (index, chip) in self.agent_chips.iter().enumerate() {
                                    let label = match chip {
                                        agent::Chip::File(path) => name(path),
                                        agent::Chip::Output => "Ostatni wynik".into(),
                                    };
                                    Frame::new()
                                        .fill(pal().active)
                                        .corner_radius(8.0)
                                        .inner_margin(egui::Margin::symmetric(7, 2))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(label).size(12.0).color(pal().ink),
                                            );
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("×").size(12.0),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text("Usuń z kontekstu")
                                                .clicked()
                                            {
                                                remove = Some(index);
                                            }
                                        });
                                }
                            });
                        }
                        if let Some(index) = remove {
                            self.agent_chips.remove(index);
                        }
                        let prompt_id = egui::Id::new("agent-prompt");
                        let submit = ui.memory(|memory| memory.has_focus(prompt_id))
                            && ui.input_mut(|input| {
                                input.consume_key(egui::Modifiers::NONE, Key::Enter)
                            });
                        if submit
                            && !self.prompt.trim().is_empty()
                            && self.agent_job.is_none()
                            && self.workspace.is_some()
                        {
                            self.send_agent(ctx);
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut self.prompt)
                                .id(prompt_id)
                                .frame(false)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text(self.agent_mode.hint()),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for mode in agent::Mode::ALL {
                                if ui
                                    .selectable_label(
                                        self.agent_mode == mode,
                                        RichText::new(mode.title()).size(12.0),
                                    )
                                    .clicked()
                                {
                                    self.agent_mode = mode;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if let Some(index) = self.active {
                                if ui
                                    .add(egui::Button::new("Fragment").frame(false))
                                    .on_hover_text("Dołącz zaznaczenie z edytora")
                                    .clicked()
                                {
                                    self.attach_editor(ctx, index);
                                }
                                let file = agent::Chip::File(self.tabs[index].relative.clone());
                                if !self.agent_chips.contains(&file)
                                    && ui
                                        .add(egui::Button::new("Plik").frame(false))
                                        .on_hover_text("Dodaj aktywny plik do kontekstu")
                                        .clicked()
                                {
                                    self.agent_chips.push(file);
                                }
                            }
                            if !self.execution.log(Stream::Output).trim().is_empty()
                                && !self.agent_chips.contains(&agent::Chip::Output)
                                && ui
                                    .add(egui::Button::new("Wynik").frame(false))
                                    .on_hover_text("Dodaj ostatni wynik uruchomienia do kontekstu")
                                    .clicked()
                            {
                                self.agent_chips.push(agent::Chip::Output);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if self.agent_job.is_some() {
                                        if ui.button("Przerwij").clicked() {
                                            self.agent_job = None;
                                            self.fix = None;
                                            if let Some(turn) = self.agent_turns.last_mut() {
                                                turn.result = Some("Przerwano.".into());
                                            }
                                            self.review_work();
                                        }
                                    } else if ui
                                        .add_enabled(
                                            !self.prompt.trim().is_empty()
                                                && self.workspace.is_some(),
                                            egui::Button::new(
                                                RichText::new("↑").size(17.0).color(pal().base),
                                            )
                                            .fill(pal().accent)
                                            .min_size(egui::vec2(30.0, 30.0)),
                                        )
                                        .on_hover_text(
                                            "Wyślij do agenta (Enter, nowa linia: Shift+Enter)",
                                        )
                                        .clicked()
                                    {
                                        self.send_agent(ctx);
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            self.engine_label,
                            self.agent_mode.footer()
                        ))
                        .size(11.0)
                        .color(pal().muted),
                    );
                });
            });
    }

    fn attach_editor(&mut self, ctx: &Context, index: usize) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let id = editor_id(Some(workspace.root()), &tab.relative);
        let state = egui::TextEdit::load_state(ctx, id);
        let selection = state
            .and_then(|state| state.cursor.char_range())
            .filter(|range| range.primary.index != range.secondary.index);
        let Some(range) = selection else {
            self.status = "Zaznacz kod, który chcesz dołączyć do Agenta.".into();
            return;
        };
        let [start, end] = range.sorted();
        let fragment = &tab.text[byte_at(&tab.text, start.index)..byte_at(&tab.text, end.index)];
        let text: String = fragment.chars().take(12_000).collect();
        let first_line = language::position(&tab.text, start.index).line + 1;
        let last_line = first_line + text.bytes().filter(|byte| *byte == b'\n').count();
        self.attachment = Some(Attachment {
            path: tab.relative.clone(),
            text,
            first_line,
            last_line,
        });
        self.agent = true;
        self.agent_activity = false;
    }

    pub(super) fn send_agent(&mut self, ctx: &Context) {
        if self.workspace.is_none() {
            return;
        }
        let prompt = std::mem::take(&mut self.prompt);
        let attachment = self.attachment.take();
        let context = agent::context(&self.agent_chips, self.execution.log(Stream::Output));
        let engine = self
            .workspace
            .as_ref()
            .and_then(|workspace| agent::choose(&workspace.settings.agent).ok())
            .map_or("", agent::Engine::name);
        let history = agent::conversation(&self.agent_turns, self.agent_session, engine);
        let request = attachment.as_ref().map_or_else(
            || prompt.clone(),
            |attachment| {
                format!(
                    "{prompt}\n\nZaznaczenie z {} (wiersze {}–{}):\n{}",
                    attachment.path.display(),
                    attachment.first_line,
                    attachment.last_line,
                    attachment.text
                )
            },
        );
        let path = attachment.map(|item| item.path);
        let request = format!("{history}{request}{context}");
        let (request, purpose) = match self.agent_mode {
            agent::Mode::Ask => (request, agent::Purpose::Chat),
            agent::Mode::Plan => (
                format!(
                    "{request}\n\nRozpisz plan pracy jako listę numerowanych kroków: co i w których plikach trzeba zmienić oraz jak to sprawdzić. Nie zmieniaj plików."
                ),
                agent::Purpose::Steps,
            ),
            agent::Mode::Propose => (proposal::prompt(&request), agent::Purpose::Propose(request)),
            agent::Mode::Execute => {
                if self.start_work(prompt.clone(), &request, ctx) {
                    if let Some(turn) = self.agent_turns.last_mut() {
                        turn.attachment = path;
                    }
                } else {
                    self.prompt = prompt;
                }
                return;
            }
        };
        if self.start_agent(prompt, request, agent::Access::Read, purpose, ctx) {
            if let Some(turn) = self.agent_turns.last_mut() {
                turn.attachment = path;
            }
        }
    }

    fn result_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut open = None;
        let mut make_action = None;
        if let Some(dock) = self.dock {
            self.last_dock = dock;
        }
        if self.make.is_none() {
            self.make = self
                .workspace
                .as_ref()
                .map(|workspace| make::targets(workspace.root()));
        }
        let has_make = self
            .make
            .as_ref()
            .is_some_and(|targets| !targets.is_empty());
        let panel = if self.dock_max {
            egui::TopBottomPanel::bottom("dock-max")
                .exact_height((ui.available_height() - 48.0).max(100.0))
                .resizable(false)
        } else {
            egui::TopBottomPanel::bottom("dock")
                .default_height(216.0)
                .min_height(100.0)
                .resizable(true)
        };
        panel.frame(Frame::new().fill(pal().terminal))
            .show_inside(ui, |ui| {
                // egui stores the panel height from its content, so short content would undo a resize.
                ui.set_min_height(ui.max_rect().height());
                let header = Frame::new().fill(pal().panel).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(7.0);
                        for (dock, icon, label) in [
                            (Dock::Process(Stream::Terminal),4,"Terminal"),
                            (Dock::Problems,6,"Problemy"),
                            (Dock::Git,2,"Git"),
                            (Dock::Process(Stream::Output),3,"Wynik"),
                            (Dock::Make,10,"Make"),
                            (Dock::Elasticsearch,3,"Wynik ES"),
                            (Dock::Http,5,"Wynik HTTP"),
                            (Dock::Sql,8,"Wynik SQL"),
                            (Dock::Usages,5,"Użycia"),
                        ] {
                            if dock == Dock::Make && !has_make { continue; }
                            let count = self.git.status.as_ref().filter(|_| dock == Dock::Git).map(git::Status::count);
                            if chrome::tab(ui,self.icon_atlas.as_ref(),Some(icon),label,self.dock == Some(dock),count).clicked() {
                                self.dock = Some(dock);
                                self.git.wanted |= dock == Dock::Git;
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(7.0);
                            if chrome::icon_button(ui,self.icon_atlas.as_ref(),11,"Ukryj panel (⌘/Ctrl+J)",false).clicked() { self.dock=None; }
                            if chrome::maximize_button(ui,self.dock_max).clicked() { self.dock_max = !self.dock_max; }
                        });
                    });
                });
                chrome::bottom_border(ui,header.response.rect,pal().line);
                Frame::new().inner_margin(egui::Margin::symmetric(12,6)).show(ui, |ui| {
                    if self.dock == Some(Dock::Process(Stream::Terminal)) {
                        ui.horizontal(|ui| {
                            if ui.selectable_label(self.shell_mode, "Powłoka").on_hover_text("Interaktywna powłoka w pseudoterminalu").clicked() {
                                self.shell_mode = true;
                                self.shell_focus = true;
                            }
                            if ui.selectable_label(!self.shell_mode, "Polecenia").on_hover_text("Pojedyncze polecenia z historią (sh -c)").clicked() {
                                self.shell_mode = false;
                            }
                            if let Some(shell) = self.shell.as_ref().filter(|_| self.shell_mode) {
                                if ui.small_button("Kopiuj ekran").on_hover_text("Ctrl+C w powłoce przerywa polecenie").clicked() {
                                    ui.ctx().copy_text(shell.contents());
                                }
                            }
                            if self.shell_mode && self.shell.is_some() && ui.small_button("Nowa powłoka").clicked() {
                                self.shell = None;
                                self.shell_error = None;
                                self.shell_focus = true;
                            }
                        });
                        if self.shell_mode {
                            self.shell_view(ui, ctx);
                            return;
                        }
                        self.terminal_input(ui,ctx);
                    }
                    if self.dock == Some(Dock::Process(Stream::Output)) { self.fix_bar(ui,ctx); }
                    if self.dock == Some(Dock::Problems) && self.problem_counts().0 > 0 && ui.add_enabled(self.agent_job.is_none(), egui::Button::new("Napraw błędy z agentem")).on_hover_text("Agent poprawia kod na podstawie błędów z serwerów językowych").clicked() { self.fix_problems(ctx); }
                    if self.dock == Some(Dock::Git) { self.history_view(ui,ctx); return; }
                    egui::ScrollArea::vertical().id_salt("dock-content").stick_to_bottom(matches!(self.dock,Some(Dock::Process(Stream::Terminal | Stream::Output)))).show(ui, |ui| {
                        match self.dock {
                            Some(Dock::Process(stream)) => {
                                let log = self.execution.log(stream);
                                if log.is_empty() && stream == Stream::Output { ui.label(RichText::new("Wynik pojawi się po uruchomieniu zadania.").color(pal().muted)); }
                                if !log.is_empty() { ui.add(egui::Label::new(RichText::new(log).monospace()).selectable(true).wrap()); }
                                if self.execution.active.as_ref().is_some_and(|(active,_)| *active == stream) { ui.spinner(); }
                            }
                            Some(Dock::Usages) => {
                                if self.usages.is_empty() { ui.label("Brak lokalizacji. Kliknij symbol i wybierz Pokaż użycia."); }
                                for location in &self.usages {
                                    if self.location_row(ui,location,"") { open = Some(location.clone()); }
                                }
                            }
                            Some(Dock::Elasticsearch) => {
                                ui.add(egui::Label::new(RichText::new(&self.elastic.result).monospace()).selectable(true).wrap());
                            }
                            Some(Dock::Sql) => self.sql_result(ui),
                            Some(Dock::Http) => {
                                if self.http.result.is_empty() { ui.label(RichText::new("Odpowiedź pojawi się po wysłaniu żądania z pliku .http.").color(pal().muted)); }
                                ui.add(egui::Label::new(RichText::new(&self.http.result).monospace()).selectable(true).wrap());
                                if self.http.job.is_some() { ui.spinner(); }
                            }
                            Some(Dock::Problems) => {
                                if self.diagnostics.values().all(Vec::is_empty) { ui.label("Serwery językowe nie zgłosiły problemów."); }
                                for (uri,diagnostics) in &self.diagnostics {
                                    for diagnostic in diagnostics {
                                        if let Ok(range) = serde_json::from_value(diagnostic["range"].clone()) {
                                            let location = Location {uri:uri.clone(),range};
                                            if self.location_row(ui,&location,diagnostic["message"].as_str().unwrap_or_default()) { open=Some(location); }
                                        }
                                    }
                                }
                            }
                            Some(Dock::Make) => {
                                let busy = self.execution.active.is_some();
                                for target in self.make.iter().flatten() {
                                    ui.horizontal(|ui| {
                                        let (rect, run) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                                        if run.hovered() && !busy { ui.painter().rect_filled(rect, 5.0, pal().hover); }
                                        paint_icon(ui, self.icon_atlas.as_ref(), 10, rect.center(), 12.0, if busy { pal().muted } else { pal().green });
                                        if run.on_hover_text(format!("make {}", target.name)).clicked() && !busy {
                                            make_action = Some(MakeAction::Run(target.name.clone()));
                                        }
                                        ui.label(RichText::new(&target.name).monospace().color(pal().ink));
                                        if !target.description.is_empty() {
                                            ui.label(RichText::new(&target.description).color(pal().muted));
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.link(RichText::new(format!("Makefile:{}", target.line + 1)).monospace().size(11.5)).clicked() {
                                                make_action = Some(MakeAction::Open(target.line));
                                            }
                                        });
                                    });
                                }
                            }
                            Some(Dock::Git) | None => {}
                        }
                    });
                });
            });
        if let Some(location) = open {
            self.navigate(&location);
        }
        match make_action {
            Some(MakeAction::Run(target)) => self.run_make(&target, ctx),
            Some(MakeAction::Open(line)) => {
                self.open_at(
                    Path::new("Makefile"),
                    language::Position { line, character: 0 },
                );
            }
            None => {}
        }
    }

    fn terminal_input(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let mut remember = false;
        egui::TopBottomPanel::bottom("command-line")
            .show_separator_line(false)
            .frame(Frame::new())
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("›").monospace().color(pal().accent));
                    let busy = self.execution.active.is_some();
                    let id = egui::Id::new("terminal-input");
                    if ui.memory(|memory| memory.has_focus(id)) {
                        let (up, down) = ui.input_mut(|input| {
                            (
                                input.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                                input.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                            )
                        });
                        let recalled = if up {
                            self.command_history.previous(&self.command_line)
                        } else if down {
                            self.command_history.next()
                        } else {
                            None
                        };
                        if let Some(line) = recalled {
                            self.command_line = line.to_owned();
                            let mut state =
                                egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                            state
                                .cursor
                                .set_char_range(Some(CCursorRange::one(CCursor::new(
                                    self.command_line.chars().count(),
                                ))));
                            state.store(ui.ctx(), id);
                        }
                    }
                    let input = ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.command_line)
                            .id(id)
                            .frame(false)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("Wpisz polecenie…")
                            .desired_width((ui.available_width() - 73.0).max(85.0)),
                    );
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    if busy {
                        if ui.small_button("Zatrzymaj").clicked() {
                            self.execution.stop();
                        }
                    } else {
                        let clean = self.command_line.trim().is_empty();
                        if !clean && (ui.small_button("Uruchom").clicked() || enter) {
                            let line = std::mem::take(&mut self.command_line);
                            self.command_history.push(&line);
                            remember = true;
                            self.execution.start(
                                Stream::Terminal,
                                workspace::terminal(
                                    workspace.root(),
                                    &line,
                                    &workspace.settings.variables(&self.environment),
                                    ctx,
                                ),
                                &line,
                            );
                            input.request_focus();
                        } else if clean && ui.small_button("Wyczyść").clicked() {
                            self.execution.clear(Stream::Terminal);
                        }
                    }
                });
            });
        if remember {
            self.persist_session();
        }
    }

    fn location_row(&self, ui: &mut Ui, location: &Location, detail: &str) -> bool {
        let Ok(path) = location.uri.to_file_path() else {
            return false;
        };
        let display = self
            .workspace
            .as_ref()
            .and_then(|workspace| path.strip_prefix(workspace.root()).ok())
            .unwrap_or(&path);
        ui.selectable_label(
            false,
            format!(
                "{}:{}:{}  {detail}",
                display.display(),
                location.range.start.line + 1,
                location.range.start.character + 1
            ),
        )
        .clicked()
    }
}

enum SearchItem {
    File(PathBuf),
    OpenProject,
    NewScratch,
    Scratches,
    Plugins,
    Refresh,
    Save,
    CloseProject,
    ProjectMap,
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
            | Self::Shelves
            | Self::SearchMeaning(_)
            | Self::SearchCode(_) => app.workspace.is_some(),
            Self::Save => app.active.is_some(),
        }
    }
}

impl App {
    pub(super) fn selected_text(&self, ctx: &Context) -> Option<String> {
        let tab = self.active.and_then(|index| self.tabs.get(index))?;
        let id = editor_id(self.workspace.as_ref().map(Workspace::root), &tab.relative);
        let range = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?;
        let (a, b) = (
            range.primary.index.min(range.secondary.index),
            range.primary.index.max(range.secondary.index),
        );
        (a != b).then(|| tab.text.chars().skip(a).take(b - a).collect())
    }
}

pub(super) fn editor_id(root: Option<&Path>, path: &Path) -> egui::Id {
    egui::Id::new(("document", root, path))
}

impl App {
    pub(super) fn workbench(&mut self, ctx: &Context) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal().base))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if self.dock.is_some() {
                    self.result_panel(ui, ctx);
                }
                if self.tabs.is_empty() && self.tools.is_empty() {
                    self.tool_rect = None;
                    ui.vertical_centered(|ui| {
                        ui.add_space(((ui.available_height() - 150.0) / 2.0).max(0.0));
                        if let Some(logo) = &self.logo {
                            ui.image((logo.id(), egui::vec2(64.0, 64.0)));
                        }
                        ui.add_space(14.0);
                        let project = self.workspace.is_some();
                        let (hint, action) = if project {
                            ("Otwórz plik z projektu", "Szukaj pliku")
                        } else {
                            ("Otwórz katalog, aby zacząć", "Otwórz projekt")
                        };
                        ui.label(RichText::new(hint).size(15.0).color(pal().muted));
                        ui.add_space(12.0);
                        let shortcut = match (project, cfg!(target_os = "macos")) {
                            (false, _) => "",
                            (true, true) => "   ⌘ P",
                            (true, false) => "   Ctrl P",
                        };
                        let button = egui::Button::new(
                            RichText::new(format!("{action}{shortcut}")).color(pal().ink),
                        )
                        .fill(pal().card)
                        .stroke(Stroke::new(1.0_f32, pal().line))
                        .corner_radius(7.0)
                        .min_size(egui::vec2(160.0, 32.0));
                        if ui.add(button).clicked() {
                            if project {
                                self.palette = true;
                                self.palette_focus = true;
                            } else {
                                self.pick_project(ctx);
                            }
                        }
                    });
                    return;
                }

                let TabActions {
                    select,
                    close,
                    search,
                    tool_select,
                    tool_close,
                } = self.editor_tabs(ui);
                if search {
                    self.palette = false;
                    self.search.files = true;
                    self.open_project_search(ctx, None);
                }
                if let Some(tool) = tool_select {
                    self.tool = Some(tool);
                }
                if let Some(tool) = tool_close {
                    self.close_tool(tool);
                }
                if let Some(index) = select {
                    self.tool = None;
                    self.select(index);
                    self.persist_session();
                }
                if let Some(index) = close {
                    self.close_tab(index);
                }
                if self.tool == Some(tools::Tool::Elasticsearch) {
                    self.tool_rect = None;
                    self.elastic_workspace_ui(ui, ctx);
                    return;
                }
                if self.tool.is_some() || self.active.is_none() {
                    self.tool_rect = Some(ui.available_rect_before_wrap());
                    if self.tool.is_none() {
                        self.tool = self.tools.last().copied();
                    }
                    return;
                }
                self.tool_rect = None;
                let Some(index) = self.active else {
                    return;
                };
                let mut request = self.editor_toolbar(ui, index);
                if self.tabs[index]
                    .relative
                    .extension()
                    .and_then(|e| e.to_str())
                    == Some("es")
                {
                    ui.horizontal(|ui| {
                        ui.label(format!("Elasticsearch · {}", self.environment));
                        if ui.button("Wykonaj ⌘/Ctrl+Enter").clicked() {
                            self.execute_elastic_tab(ctx);
                        }
                    });
                }
                if self.tabs[index]
                    .relative
                    .extension()
                    .and_then(|e| e.to_str())
                    == Some("sql")
                {
                    self.sql_bar(ui, ctx);
                }
                if self.tabs[index]
                    .relative
                    .extension()
                    .and_then(|e| e.to_str())
                    == Some("http")
                {
                    ui.horizontal(|ui| {
                        ui.label(format!("HTTP · zmienne środowiska {}", self.environment));
                        if ui
                            .add_enabled(
                                self.http.job.is_none(),
                                egui::Button::new("Wyślij ⌘/Ctrl+Enter"),
                            )
                            .on_hover_text("Wysyła żądanie, w którym stoi kursor")
                            .clicked()
                        {
                            self.execute_http_tab(ctx);
                        }
                    });
                }
                let line_edit = std::mem::take(&mut self.line_edited);
                let tab = &mut self.tabs[index];
                let line_count = tab.text.bytes().filter(|b| *b == b'\n').count() + 1;
                let syntax =
                    self.syntax
                        .find_syntax_by_token(&name(&tab.relative))
                        .or_else(|| {
                            tab.relative
                                .extension()
                                .and_then(|ext| ext.to_str())
                                .and_then(|ext| {
                                    self.syntax.find_syntax_by_extension(ext).or_else(|| {
                                        self.syntax.find_syntax_by_extension(match ext {
                                            "ts" | "tsx" | "jsx" | "mts" | "cts" | "mjs"
                                            | "cjs" => "js",
                                            "vue" | "svelte" => "html",
                                            _ => ext,
                                        })
                                    })
                                })
                        })
                        .unwrap_or_else(|| self.syntax.find_syntax_plain_text());
                let theme = &self.themes.themes["base16-ocean.dark"];
                let syntax_set = &self.syntax;
                let id = editor_id(self.workspace.as_ref().map(Workspace::root), &tab.relative);
                let jump = self.jump.take();
                let jump_end = self.jump_end.take();
                if let Some(jump) = jump {
                    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                    let end = jump_end.filter(|end| *end > jump).unwrap_or(jump);
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(jump),
                        CCursor::new(end),
                    )));
                    state.store(ctx, id);
                    tab.cursor = end;
                }
                if std::mem::take(&mut self.focus_editor) {
                    ctx.memory_mut(|mem| mem.request_focus(id));
                }
                let mut changed = false;
                let mut indented = line_edit;
                let mut caret = None;
                let previous_cursor = tab.cursor;
                let show_map = self.preferences.minimap && ui.available_width() > 425.0;
                let font_size = self.preferences.font_size;
                let row_height = self.preferences.row_height();
                let line_numbers = self.preferences.line_numbers;
                let gutter_width = if line_numbers {
                    (font_size * 3.8).round()
                } else {
                    18.0
                };
                if ctx.memory(|memory| memory.has_focus(id)) {
                    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                    let single = state
                        .cursor
                        .char_range()
                        .is_none_or(|range| range.primary == range.secondary);
                    if single
                        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Tab))
                    {
                        let insert = preferences::indentation(
                            &tab.text,
                            tab.cursor,
                            self.preferences.indent,
                            preferences::uses_tabs(&tab.text),
                        );
                        let byte = tab
                            .text
                            .char_indices()
                            .nth(tab.cursor)
                            .map_or(tab.text.len(), |(byte, _)| byte);
                        tab.text.insert_str(byte, &insert);
                        tab.cursor += insert.chars().count();
                        state
                            .cursor
                            .set_char_range(Some(CCursorRange::one(CCursor::new(tab.cursor))));
                        state.store(ctx, id);
                        indented = true;
                    }
                }
                let minimap = show_map.then(|| {
                    let rect = ui.available_rect_before_wrap();
                    egui::Rect::from_min_max(
                        egui::pos2(rect.right() - 62.0, rect.top()),
                        rect.right_bottom(),
                    )
                });
                let editor_right = minimap.map_or(ui.max_rect().right(), |rect| rect.left());
                ui.scope(|ui| {
                    ui.set_max_width((editor_right - ui.cursor().left()).max(100.0));
                    egui::ScrollArea::both()
                        .id_salt(id)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(12.0);
                            ui.horizontal_top(|ui| {
                                let font = FontId::monospace(font_size);
                                let width = ui.available_width();
                                let viewport = ui.clip_rect();
                                let (gutter, _) = ui.allocate_exact_size(
                                    egui::vec2(gutter_width, row_height * line_count as f32 + 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().vline(
                                    gutter.right(),
                                    viewport.y_range(),
                                    Stroke::new(1.0_f32, pal().soft_line),
                                );
                                let active_row = ui.painter().add(egui::Shape::Noop);
                                ui.add_space(2.0);
                                let mut layout = |ui: &Ui, text: &str, _: f32| {
                                    let highlight =
                                        tab.highlight.get_or_insert_with(Highlight::default);
                                    if highlight.job.text != text {
                                        highlight.update(
                                            text, syntax, syntax_set, theme, &font, row_height,
                                        );
                                    }
                                    ui.fonts(|fonts| fonts.layout_job(highlight.job.clone()))
                                };
                                let output = egui::TextEdit::multiline(&mut tab.text)
                                    .id(id)
                                    .code_editor()
                                    .desired_rows(1)
                                    .desired_width((width - gutter_width - 3.0).max(100.0))
                                    .font(font.clone())
                                    .frame(false)
                                    .layouter(&mut layout)
                                    .show(ui);
                                let start =
                                    whole((viewport.top() - output.galley_pos.y) / row_height);
                                let end = whole(
                                    ((viewport.bottom() - output.galley_pos.y) / row_height).ceil(),
                                )
                                .min(line_count);
                                let active_line = language::position(&tab.text, tab.cursor).line;
                                let top = output.galley_pos.y + row_height * active_line as f32;
                                let row = egui::Rect::from_min_max(
                                    egui::pos2(gutter.left(), top),
                                    egui::pos2(viewport.right(), top + row_height),
                                );
                                ui.painter().set(
                                    active_row,
                                    egui::Shape::rect_filled(row, 0.0, pal().current_line),
                                );
                                ui.painter().vline(
                                    gutter.left() + 9.0,
                                    (top + 4.0)..=(top + row_height - 4.0),
                                    Stroke::new(2.0_f32, pal().accent),
                                );
                                if jump.is_some() {
                                    ui.scroll_to_rect(
                                        egui::Rect::from_min_size(
                                            egui::pos2(output.galley_pos.x, top),
                                            egui::vec2(1.0, row_height),
                                        ),
                                        Some(egui::Align::Center),
                                    );
                                }
                                for line in (start..end).filter(|_| line_numbers) {
                                    ui.painter().text(
                                        egui::pos2(
                                            gutter.right() - 9.0,
                                            output.galley_pos.y + row_height * (line as f32 + 0.5),
                                        ),
                                        egui::Align2::RIGHT_CENTER,
                                        line + 1,
                                        font.clone(),
                                        if line == active_line {
                                            pal().accent
                                        } else {
                                            pal().muted
                                        },
                                    );
                                }
                                if let Some(cursor) = output.cursor_range {
                                    tab.cursor = cursor.primary.ccursor.index;
                                    let scene = output
                                        .galley
                                        .pos_from_cursor(&cursor.primary)
                                        .translate(output.galley_pos.to_vec2());
                                    if viewport.intersects(scene.expand(1.0)) {
                                        caret = Some(scene.left_bottom());
                                    }
                                }
                                changed = output.response.changed() || indented;
                                if !changed
                                    && output.response.clicked()
                                    && (ui.input(|input| input.modifiers.command)
                                        || looks_like_symbol(&tab.text, tab.cursor))
                                {
                                    request = Some(Operation::References);
                                }
                                if !changed && output.response.double_clicked() {
                                    tab.cursor = output.cursor_range.map_or(tab.cursor, |range| {
                                        range.sorted_cursors()[0].ccursor.index
                                    });
                                    request = Some(Operation::References);
                                }
                                output.response.context_menu(|ui| {
                                    for (operation, title) in [
                                        (Operation::References, "Pokaż użycia"),
                                        (Operation::Definition, "Przejdź do definicji"),
                                        (Operation::Hover, "Typ i dokumentacja"),
                                        (Operation::CallHierarchy, "Ślad wykonania"),
                                    ] {
                                        if ui.button(title).clicked() {
                                            request = Some(operation);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                        });
                });
                if let Some(rect) = minimap {
                    if let Some(line) = minimap_view(
                        ui,
                        rect,
                        tab.highlight
                            .as_ref()
                            .map_or(&[], |highlight| highlight.rows.as_slice()),
                        line_count,
                        language::position(&tab.text, tab.cursor).line,
                    ) {
                        self.jump = Some(language::offset(
                            &tab.text,
                            language::Position { line, character: 0 },
                        ));
                        self.focus_editor = true;
                        ctx.request_repaint();
                    }
                }
                if changed {
                    tab.changes += 1;
                }
                if changed || previous_cursor != tab.cursor || request.is_some() {
                    self.reset_suggestions();
                }
                if changed {
                    self.last_edit = Instant::now();
                    self.auto_complete = true;
                    ctx.request_repaint_after(Duration::from_millis(300));
                }
                if let Some(operation) = request {
                    self.request(operation, ctx, false);
                }
                if let Some(caret) = caret {
                    self.language_popup(ctx, caret);
                }
            });
    }

    fn editor_tabs(&self, ui: &mut Ui) -> TabActions {
        let atlas = self.icon_atlas.as_ref();
        let mut select = None;
        let mut close = None;
        let mut search = false;
        let mut tool_select = None;
        let mut tool_close = None;
        let bar = Frame::new().fill(pal().side).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (index, tab) in self.tabs.iter().enumerate() {
                            let label = name(&tab.relative);
                            let (badge, color) = file_badge(&tab.relative);
                            let text_width = ui
                                .painter()
                                .layout_no_wrap(
                                    label.clone(),
                                    FontId::proportional(13.0),
                                    pal().ink,
                                )
                                .size()
                                .x;
                            let width = (text_width + 72.0).clamp(112.0, 230.0);
                            let (rect, _) = ui
                                .allocate_exact_size(egui::vec2(width, 42.0), egui::Sense::hover());
                            let close_rect = egui::Rect::from_center_size(
                                egui::pos2(rect.right() - 15.0, rect.center().y),
                                egui::vec2(23.0, 23.0),
                            );
                            let open_rect = egui::Rect::from_min_max(
                                rect.min,
                                egui::pos2(close_rect.left(), rect.bottom()),
                            );
                            let open = ui
                                .interact(
                                    open_rect,
                                    ui.id().with(("select", index)),
                                    egui::Sense::click(),
                                )
                                .on_hover_text(tab.relative.display().to_string());
                            let dismiss = ui
                                .interact(
                                    close_rect,
                                    ui.id().with(("close", index)),
                                    egui::Sense::click(),
                                )
                                .on_hover_text("Zamknij kartę");
                            let active = self.active == Some(index) && self.tool.is_none();
                            if active || open.hovered() || dismiss.hovered() {
                                ui.painter().rect_filled(rect, 0.0, pal().card);
                            }
                            open.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    true,
                                    active,
                                    &label,
                                )
                            });
                            dismiss.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    "Zamknij kartę",
                                )
                            });
                            if dismiss.hovered() {
                                ui.painter().rect_filled(close_rect, 5.0, pal().hover);
                            }
                            let ink = if active { pal().ink } else { pal().muted };
                            paint_clipped(
                                ui,
                                open_rect,
                                12.0,
                                badge,
                                FontId::monospace(10.0),
                                color,
                            );
                            paint_clipped(
                                ui,
                                open_rect,
                                34.0,
                                &label,
                                FontId::proportional(13.0),
                                ink,
                            );
                            if tab.dirty() && !dismiss.hovered() {
                                ui.painter()
                                    .circle_filled(close_rect.center(), 3.0, pal().amber);
                            } else {
                                paint_icon(ui, atlas, 11, close_rect.center(), 11.0, pal().muted);
                            }
                            ui.painter().vline(
                                rect.right(),
                                rect.y_range(),
                                Stroke::new(1.0_f32, pal().soft_line),
                            );
                            if active {
                                chrome::underline(ui, rect, 9.0);
                            }
                            if open.clicked() {
                                select = Some(index);
                            }
                            if dismiss.clicked() || open.middle_clicked() {
                                close = Some(index);
                            }
                        }
                        for &tool in &self.tools {
                            ui.add_space(4.0);
                            let tab = chrome::tab(
                                ui,
                                None,
                                None,
                                tool.title(),
                                self.tool == Some(tool),
                                None,
                            );
                            if tab.clicked() {
                                tool_select = Some(tool);
                            }
                            if tab.middle_clicked()
                                || chrome::icon_button(ui, atlas, 11, "Zamknij kartę", false)
                                    .clicked()
                            {
                                tool_close = Some(tool);
                            }
                        }
                        ui.add_space(5.0);
                        search = chrome::icon_button(
                            ui,
                            atlas,
                            9,
                            "Otwórz plik (szukaj po nazwie)",
                            false,
                        )
                        .clicked();
                    });
                });
        });
        chrome::bottom_border(ui, bar.response.rect, pal().line);
        TabActions {
            select,
            close,
            search,
            tool_select,
            tool_close,
        }
    }

    fn editor_toolbar(&mut self, ui: &mut Ui, index: usize) -> Option<Operation> {
        let mut request = None;
        let mut save = false;
        let mut revert = false;
        let mut attach = false;
        let mut explain = false;
        let mut compare = false;
        let tab = &self.tabs[index];
        let changed = self.git.mark(&tab.relative).is_some_and(|mark| mark != 'U')
            || (tab.dirty() && self.git.status.is_some());
        let path = tab
            .relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("   ›   ");
        let crumbs = self.workspace.as_ref().map_or_else(
            || path.clone(),
            |workspace| format!("{}   ›   {path}", name(workspace.root())),
        );
        let toolbar = Frame::new()
            .inner_margin(egui::Margin::symmetric(14, 0))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 39.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            attach = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Do agenta")
                                            .size(12.5)
                                            .strong()
                                            .color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Dołącz zaznaczenie do rozmowy z agentem")
                                .clicked();
                            explain = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Wyjaśnij")
                                            .size(12.5)
                                            .strong()
                                            .color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Agent wyjaśnia zaznaczenie (albo cały plik)")
                                .clicked();
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Ślad")
                                            .size(12.5)
                                            .strong()
                                            .color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Drzewo wywołań funkcji pod kursorem (Ctrl+Alt+H)")
                                .clicked()
                            {
                                request = Some(Operation::CallHierarchy);
                            }
                            if changed {
                                compare = chrome::icon_button(
                                    ui,
                                    self.icon_atlas.as_ref(),
                                    2,
                                    "Porównaj z HEAD",
                                    false,
                                )
                                .clicked();
                            }
                            if chrome::tab(
                                ui,
                                self.icon_atlas.as_ref(),
                                Some(5),
                                "Użycia",
                                false,
                                None,
                            )
                            .clicked()
                            {
                                request = Some(Operation::References);
                            }
                            ui.menu_button("Kod", |ui| {
                                for (operation, title) in [
                                    (Operation::Complete, "Podpowiedzi"),
                                    (Operation::References, "Pokaż użycia"),
                                    (Operation::Definition, "Przejdź do definicji"),
                                    (Operation::Hover, "Typ i dokumentacja"),
                                    (Operation::CallHierarchy, "Ślad wykonania (Ctrl+Alt+H)"),
                                ] {
                                    if ui.button(title).clicked() {
                                        request = Some(operation);
                                        ui.close_menu();
                                    }
                                }
                                if ui.button("Zapisz plik").clicked() {
                                    save = true;
                                    ui.close_menu();
                                }
                                if ui.button("Wczytaj plik ponownie").clicked() {
                                    revert = true;
                                    ui.close_menu();
                                }
                            });
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 39.0),
                                egui::Sense::hover(),
                            );
                            paint_clipped(
                                ui,
                                rect,
                                0.0,
                                &crumbs,
                                FontId::proportional(12.0),
                                pal().muted,
                            );
                            response.on_hover_text(&crumbs);
                        });
                    },
                );
            });
        chrome::bottom_border(ui, toolbar.response.rect, pal().soft_line);
        if save {
            self.save();
        }
        if revert {
            self.revert();
        }
        if attach {
            self.attach_editor(ui.ctx(), index);
        }
        if explain {
            self.explain_selection(index, ui.ctx());
        }
        if compare {
            let path = self.tabs[index].relative.clone();
            self.compare_with_head(&path, ui.ctx());
        }
        if self.find_open {
            Frame::new().inner_margin(8.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let input = ui.text_edit_singleline(&mut self.find);
                    if ui.button("Następne").clicked()
                        || (input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)))
                    {
                        self.find_next();
                    }
                    if ui.small_button("×").clicked() {
                        self.find_open = false;
                    }
                });
            });
        }
        request
    }

    fn language_popup(&mut self, ctx: &Context, caret: egui::Pos2) {
        if self.completions.is_empty() && self.hover.is_none() {
            return;
        }
        if self.completions.is_empty() {
            let mut visible = true;
            egui::Window::new("Dokumentacja")
                .open(&mut visible)
                .id(egui::Id::new("language-popup"))
                .fixed_pos(caret + egui::vec2(0.0, 4.0))
                .constrain(true)
                .collapsible(false)
                .default_width(370.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            if let Some(text) = &self.hover {
                                ui.add(egui::Label::new(text).selectable(true).wrap());
                            }
                        });
                });
            if !visible {
                self.reset_suggestions();
            }
            return;
        }

        let mut choose = None;
        let scroll_to_selection = std::mem::take(&mut self.completion_scroll_to_selection);
        egui::Window::new("Podpowiedzi")
            .id(egui::Id::new("completion-popup"))
            .fixed_pos(caret + egui::vec2(0.0, 4.0))
            .constrain(true)
            .title_bar(false)
            .movable(false)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal().panel)
                    .corner_radius(10.0)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(5.0)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(90),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0_f32.min((ctx.screen_rect().width() - 24.0).max(100.0)));
                ui.spacing_mut().item_spacing.y = 2.0;
                egui::ScrollArea::vertical()
                    .id_salt("completion-list")
                    .max_height(262.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (index, suggestion) in self.completions.iter().enumerate() {
                            let selected = index == self.completion_index;
                            let response = completion_row(ui, suggestion, selected);
                            if selected && scroll_to_selection {
                                ui.scroll_to_rect(response.rect, None);
                            }
                            if response.clicked() {
                                choose = Some(index);
                            }
                        }
                    });
            });
        if let Some(index) = choose {
            self.insert_completion(index);
        }
    }

    pub(super) fn dialogs(&mut self, ctx: &Context) {
        if self.palette {
            let mut visible = true;
            egui::Window::new("Szukaj wszędzie")
                .open(&mut visible)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 98.0])
                .default_width(550.0)
                .collapsible(false)
                .resizable(false)
                .frame(
                    Frame::new()
                        .fill(pal().panel)
                        .corner_radius(12.0)
                        .stroke(Stroke::new(1.0_f32, pal().line))
                        .inner_margin(10.0),
                )
                .show(ctx, |ui| {
                    if let Some(item) = self.file_search(ui) {
                        self.perform_search(item, ctx);
                    }
                });
            self.palette &= visible;
        }
        if self.scratch_dialog {
            let mut visible = true;
            egui::Window::new("Nowy scratch")
                .open(&mut visible)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label("Nazwa z rozszerzeniem języka");
                    let input = ui.text_edit_singleline(&mut self.scratch);
                    if ui.button("Utwórz").clicked()
                        || (input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)))
                    {
                        if let Some(workspace) = &self.workspace {
                            match workspace.project.create_scratch(self.scratch.trim()) {
                                Ok(path) => {
                                    self.open_tab(&path);
                                    self.scratch_dialog = false;
                                }
                                Err(error) => {
                                    self.status = format!("Scratch: {error}");
                                }
                            }
                        }
                    }
                });
            self.scratch_dialog &= visible;
        }
        if self.confirm_close {
            egui::Window::new("Niezapisane zmiany")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Otwarte pliki zawierają niezapisane zmiany.");
                    if ui.button("Wróć do edytora").clicked() {
                        self.confirm_close = false;
                    }
                    if ui.button("Zamknij bez zapisu").clicked() {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
        }
    }

    pub(super) fn shortcuts(&mut self, ctx: &Context) {
        // Before the global keys: ⌘/Ctrl+K would otherwise also take ⌘/Ctrl+Shift+K.
        if let Some(index) = self.active.filter(|_| self.tool.is_none()) {
            self.line_edited |= self.line_shortcuts(ctx, index);
        }
        // The shell owns Ctrl keys and Escape; on macOS the Command shortcuts still work.
        let shell = ctx.memory(|memory| memory.has_focus(egui::Id::new("kern-shell")));
        // egui ignores extra Shift and Alt when matching, so Shift variants come first.
        for (modifiers, key) in [
            (egui::Modifiers::COMMAND, Key::K),
            (egui::Modifiers::COMMAND, Key::P),
            (egui::Modifiers::COMMAND, Key::J),
            (egui::Modifiers::COMMAND, Key::Comma),
            (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::S),
            (egui::Modifiers::COMMAND, Key::S),
            (egui::Modifiers::COMMAND, Key::Enter),
            (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::F),
            (egui::Modifiers::COMMAND, Key::F),
            (egui::Modifiers::COMMAND, Key::W),
            (egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::Tab),
            (egui::Modifiers::CTRL, Key::Tab),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::OpenBracket,
            ),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::CloseBracket,
            ),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::OpenCurlyBracket,
            ),
            (
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::CloseCurlyBracket,
            ),
            (egui::Modifiers::COMMAND, Key::OpenBracket),
            (egui::Modifiers::COMMAND, Key::CloseBracket),
            (egui::Modifiers::COMMAND, Key::Num1),
            (egui::Modifiers::COMMAND, Key::Num2),
            (egui::Modifiers::COMMAND, Key::Num3),
            (egui::Modifiers::COMMAND, Key::Num4),
            (egui::Modifiers::COMMAND, Key::Num5),
            (egui::Modifiers::COMMAND, Key::Num6),
            (egui::Modifiers::COMMAND, Key::Num7),
            (egui::Modifiers::COMMAND, Key::Num8),
            (egui::Modifiers::COMMAND, Key::Num9),
            (egui::Modifiers::COMMAND, Key::L),
            (egui::Modifiers::CTRL, Key::G),
            (egui::Modifiers::NONE, Key::F2),
            (egui::Modifiers::CTRL, Key::Space),
            (egui::Modifiers::SHIFT, Key::F10),
            (egui::Modifiers::SHIFT, Key::F12),
            (egui::Modifiers::CTRL | egui::Modifiers::ALT, Key::H),
            (egui::Modifiers::NONE, Key::F12),
            (egui::Modifiers::NONE, Key::Escape),
        ] {
            let mac_command = cfg!(target_os = "macos") && modifiers.command;
            if shell && !mac_command && key != Key::F10 {
                continue;
            }
            if !ctx.input_mut(|input| input.consume_key(modifiers, key)) {
                continue;
            }
            match key {
                Key::K | Key::P => {
                    self.palette = !self.palette;
                    self.palette_focus = self.palette;
                }
                Key::S if modifiers.shift => self.open_shelves(),
                Key::S => self.save(),
                Key::Comma => self.open_preferences(preferences::Page::Editor),
                Key::J => {
                    self.dock = match self.dock {
                        Some(_) => None,
                        None => Some(self.last_dock),
                    };
                    self.git.wanted |= self.dock == Some(Dock::Git);
                }
                Key::Enter
                    if ctx.memory(|memory| memory.has_focus(egui::Id::new("agent-prompt"))) =>
                {
                    if !self.prompt.trim().is_empty() && self.agent_job.is_none() {
                        self.send_agent(ctx);
                    }
                }
                Key::Enter => {
                    if self.active.is_some_and(|index| {
                        let id = editor_id(
                            self.workspace.as_ref().map(Workspace::root),
                            &self.tabs[index].relative,
                        );
                        ctx.memory(|memory| memory.has_focus(id))
                    }) {
                        self.execute_elastic_tab(ctx);
                        self.execute_http_tab(ctx);
                        self.execute_sql_tab(ctx);
                    }
                }
                Key::F if modifiers.shift => {
                    if self.search.open {
                        self.search.open = false;
                    } else {
                        self.palette = false;
                        let selection = self
                            .selected_text(ctx)
                            .filter(|text| !text.contains('\n') && text.trim().len() > 1);
                        self.open_project_search(ctx, selection);
                    }
                }
                Key::F => self.find_open = !self.find_open,
                Key::W => self.close_current(),
                Key::Tab => self.cycle_tab(if modifiers.shift { -1 } else { 1 }),
                Key::OpenBracket | Key::OpenCurlyBracket if modifiers.shift => self.cycle_tab(-1),
                Key::CloseBracket | Key::CloseCurlyBracket if modifiers.shift => self.cycle_tab(1),
                Key::OpenBracket => self.go_back(true),
                Key::CloseBracket => self.go_back(false),
                Key::Num1 => self.tab_number(1),
                Key::Num2 => self.tab_number(2),
                Key::Num3 => self.tab_number(3),
                Key::Num4 => self.tab_number(4),
                Key::Num5 => self.tab_number(5),
                Key::Num6 => self.tab_number(6),
                Key::Num7 => self.tab_number(7),
                Key::Num8 => self.tab_number(8),
                Key::Num9 => self.tab_number(9),
                Key::L | Key::G => self.open_goto(ctx),
                Key::F2 => self.open_rename(ctx),
                Key::Space => self.request(Operation::Complete, ctx, false),
                Key::F10 => self.run_task(ctx),
                Key::H => self.request(Operation::CallHierarchy, ctx, false),
                Key::F12 => self.request(
                    if modifiers.shift {
                        Operation::References
                    } else {
                        Operation::Definition
                    },
                    ctx,
                    false,
                ),
                Key::Escape => {
                    self.palette = false;
                    self.search.open = false;
                    self.scratch_dialog = false;
                    self.goto_open = false;
                    self.rename_open = false;
                    self.reset_suggestions();
                }
                _ => {}
            }
        }
        self.double_shift(ctx);
        let editor_focused = self.active.is_some_and(|index| {
            let id = editor_id(
                self.workspace.as_ref().map(Workspace::root),
                &self.tabs[index].relative,
            );
            ctx.memory(|memory| memory.has_focus(id))
        });
        if editor_focused && !self.completions.is_empty() {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                self.completion_index = (self.completion_index + 1) % self.completions.len();
                self.completion_scroll_to_selection = true;
            }
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                self.completion_index =
                    (self.completion_index + self.completions.len() - 1) % self.completions.len();
                self.completion_scroll_to_selection = true;
            }
            if ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, Key::Tab)
                    || input.consume_key(egui::Modifiers::NONE, Key::Enter)
            }) {
                self.insert_completion(self.completion_index);
            }
        }
    }
}

fn completion_row(ui: &mut Ui, suggestion: &Value, selected: bool) -> egui::Response {
    let label = suggestion["label"].as_str().unwrap_or_default();
    let detail = suggestion["detail"]
        .as_str()
        .or_else(|| suggestion["labelDetails"]["description"].as_str())
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default();
    let (badge, color) = match suggestion["kind"].as_u64() {
        Some(2..=4) => ("ƒ", pal().accent),
        Some(7 | 8 | 22 | 25) => ("T", pal().amber),
        Some(5 | 6 | 10 | 12 | 21) => ("v", pal().green),
        Some(9 | 17 | 19) => ("#", pal().muted),
        Some(14 | 15) => ("·", pal().accent),
        _ => ("•", pal().muted),
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
    });
    let painter = ui.painter();
    if selected || response.hovered() {
        painter.rect_filled(rect, 6.0, if selected { pal().active } else { pal().hover });
    }
    if selected {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 9.0), egui::vec2(2.0, 24.0)),
            1.0,
            pal().accent,
        );
    }
    let badge_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 21.0, rect.center().y),
        egui::vec2(24.0, 24.0),
    );
    painter.rect_filled(badge_rect, 6.0, pal().card);
    painter.text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        badge,
        FontId::proportional(13.0),
        color,
    );
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 42.0, rect.top()),
        egui::pos2(rect.right() - 8.0, rect.bottom()),
    );
    let text_painter = painter.with_clip_rect(text_rect);
    text_painter.text(
        egui::pos2(
            text_rect.left(),
            rect.center().y - if detail.is_empty() { 0.0 } else { 8.0 },
        ),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::monospace(13.0),
        pal().ink,
    );
    if !detail.is_empty() {
        text_painter.text(
            egui::pos2(text_rect.left(), rect.center().y + 9.0),
            egui::Align2::LEFT_CENTER,
            detail,
            FontId::proportional(11.0),
            pal().muted,
        );
    }
    response
}

impl App {
    fn double_shift(&mut self, ctx: &Context) {
        let (shift, alone, typed) = ctx.input(|input| {
            let modifiers = input.modifiers;
            (
                modifiers.shift,
                !(modifiers.ctrl || modifiers.alt || modifiers.command || modifiers.mac_cmd),
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::PointerButton { .. }
                    )
                }),
            )
        });
        if typed || !alone {
            self.shift_tap = None;
        }
        if shift && !self.shift_down && alone && !typed {
            if self
                .shift_tap
                .is_some_and(|tap| tap.elapsed() < Duration::from_millis(400))
            {
                self.shift_tap = None;
                self.search.open = false;
                self.palette = true;
                self.palette_focus = true;
            } else {
                self.shift_tap = Some(Instant::now());
            }
        }
        self.shift_down = shift;
    }
}

fn looks_like_symbol(text: &str, cursor: usize) -> bool {
    let byte = byte_at(text, cursor);
    let is_id = |ch: char| ch.is_alphanumeric() || ch == '_';
    let left = text[..byte].trim_end_matches(is_id);
    let right = text[byte..].trim_start_matches(is_id);
    let start = left.len();
    let end = text.len() - right.len();
    if start == end {
        return false;
    }
    right.trim_start().starts_with('(')
        || ["class", "interface", "trait", "struct", "enum", "type"]
            .contains(&left.split_whitespace().next_back().unwrap_or_default())
        || text[start..end]
            .chars()
            .next()
            .is_some_and(char::is_uppercase)
}

#[derive(Default)]
pub(super) struct Highlight {
    job: LayoutJob,
    rows: Vec<Vec<MapRun>>,
}

struct MapRun {
    start: usize,
    end: usize,
    color: Color32,
}

impl Highlight {
    fn update(
        &mut self,
        text: &str,
        syntax: &syntect::parsing::SyntaxReference,
        syntax_set: &SyntaxSet,
        theme: &syntect::highlighting::Theme,
        font: &FontId,
        row_height: f32,
    ) {
        self.job = LayoutJob {
            first_row_min_height: row_height,
            ..Default::default()
        };
        self.rows.clear();
        let mut highlighter = HighlightLines::new(syntax, theme);
        for line in LinesWithEndings::from(text) {
            let mut row = Vec::new();
            let parts = highlighter.highlight_line(line, syntax_set);
            let mut column = 0;
            let mut add_part = |part: &str, color| {
                self.job.append(
                    part,
                    0.0,
                    TextFormat {
                        font_id: font.clone(),
                        line_height: Some(row_height),
                        color,
                        ..Default::default()
                    },
                );
                if column < 112 && !part.trim().is_empty() {
                    let lead = part
                        .chars()
                        .take_while(|character| character.is_whitespace())
                        .count();
                    let end = column + part.trim_end().chars().count();
                    row.push(MapRun {
                        start: column + lead,
                        end,
                        color,
                    });
                }
                column += part.chars().count();
            };
            if let Ok(parts) = parts {
                for (style, part) in parts {
                    add_part(part, syntax_color(style.foreground));
                }
            } else {
                add_part(line, pal().muted);
            }
            self.rows.push(row);
        }
    }
}

fn minimap_view(
    ui: &mut Ui,
    rect: egui::Rect,
    rows: &[Vec<MapRun>],
    lines: usize,
    active: usize,
) -> Option<usize> {
    let painter = ui.painter().with_clip_rect(rect);
    let response = ui.interact(rect, ui.id().with("minimap"), egui::Sense::click());
    painter.rect_filled(rect, 0.0, pal().base);
    painter.vline(
        rect.left(),
        rect.y_range(),
        Stroke::new(1.0_f32, pal().soft_line),
    );
    let spacing = ((rect.height() - 20.0).max(1.0) / lines.max(1) as f32).min(3.0);
    let stride = whole((1.0 / spacing).ceil()).max(1);
    let top = rect.top() + 10.0;
    for (line, runs) in rows.iter().enumerate().step_by(stride) {
        let y = top + line as f32 * spacing;
        let x = rect.left() + 6.0;
        for run in runs {
            let start = x + run.start as f32 * 0.46;
            let end = (x + run.end as f32 * 0.46).min(rect.right() - 5.0);
            if end > start {
                painter.hline(
                    start..=end,
                    y,
                    Stroke::new(1.0_f32, run.color.gamma_multiply(0.52)),
                );
            }
        }
    }
    let y = top + active as f32 * spacing;
    painter.hline(
        rect.left() + 2.0..=rect.right() - 2.0,
        y,
        Stroke::new(1.0_f32, pal().accent),
    );
    response
        .interact_pointer_pos()
        .filter(|_| response.clicked())
        .map(|pos| whole((pos.y - top) / spacing).min(lines.saturating_sub(1)))
}

pub(super) fn paint_icon(
    ui: &Ui,
    atlas: Option<&egui::TextureHandle>,
    index: usize,
    center: egui::Pos2,
    size: f32,
    tint: Color32,
) {
    if let Some(atlas) = atlas {
        let start = index as f32 / 12.0;
        let end = (index + 1) as f32 / 12.0;
        ui.painter().image(
            atlas.id(),
            egui::Rect::from_center_size(center, egui::vec2(size, size)),
            egui::Rect::from_min_max(egui::pos2(start, 0.0), egui::pos2(end, 1.0)),
            tint,
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RailAction {
    Side(Sidebar),
    Elastic,
    Search,
    Terminal,
    Settings,
}

fn rail_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(60.0, 9.0), egui::Sense::hover());
    ui.painter().hline(
        rect.center().x - 16.0..=rect.center().x + 16.0,
        rect.center().y,
        Stroke::new(1.0_f32, pal().line),
    );
}

fn rail_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    label: &str,
    selected: bool,
    dot: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(60.0, 44.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let center = egui::pos2(rect.center().x, rect.top() + 13.0);
    if selected || response.hovered() {
        let color = if selected { pal().active } else { pal().side };
        ui.painter().rect_filled(
            egui::Rect::from_center_size(center, egui::vec2(43.0, 26.0)),
            13.0,
            color,
        );
    }
    let ink = if selected { pal().accent } else { pal().muted };
    match icon {
        Some(index) => paint_icon(ui, atlas, index, center, 16.0, ink),
        None => paint_gear(ui, center, ink),
    }
    if dot {
        ui.painter()
            .circle_filled(center + egui::vec2(11.0, -7.0), 2.5, pal().amber);
    }
    ui.painter().text(
        egui::pos2(center.x, rect.top() + 35.0),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        ink,
    );
    response.clicked()
}

fn paint_gear(ui: &Ui, center: egui::Pos2, ink: Color32) {
    let stroke = Stroke::new(1.4_f32, ink);
    ui.painter().circle_stroke(center, 2.4, stroke);
    ui.painter().circle_stroke(center, 5.2, stroke);
    for step in 0..8 {
        let direction = egui::Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
        ui.painter()
            .line_segment([center + direction * 5.2, center + direction * 7.6], stroke);
    }
}

fn syntax_color(color: syntect::highlighting::Color) -> Color32 {
    match (color.r, color.g, color.b) {
        (180, 142, 173) | (208, 135, 112) => pal().amber,
        (191, 97, 106) => pal().purple,
        (163, 190, 140) => pal().green,
        (143, 161, 179) | (235, 203, 139) => pal().blue,
        (101, 115, 126) => pal().comment,
        _ => Color32::from_rgb(color.r, color.g, color.b),
    }
}

enum TopAction {
    Shelves,
    Run,
    RunAndFix,
    Stop,
    Select(usize),
    Environment(String),
    EditRuns,
}

fn environment_color(name: &str, names: &[String]) -> Color32 {
    if names.first().is_some_and(|first| first == name) {
        pal().green
    } else {
        pal().amber
    }
}

enum StatusAction {
    Git,
    Project,
    Problems,
    Settings,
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

pub(super) fn language_name(path: &Path) -> String {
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
        "" | "txt" => "Tekst",
        other => return other.to_uppercase(),
    }
    .into()
}

fn status_text(ui: &mut Ui, text: &str) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(12.0), pal().muted);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 12.0, 22.0),
        egui::Sense::hover(),
    );
    let y = rect.center().y - galley.size().y / 2.0 - STATUS_TEXT_LIFT;
    ui.painter()
        .galley(egui::pos2(rect.left() + 6.0, y), galley, pal().muted);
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
    let font = FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, pal().muted);
    let inset = if icon.is_some() { 22.0 } else { 6.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + inset + 6.0, 22.0),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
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
    let font = FontId::proportional(12.0);
    let errors = ui
        .painter()
        .layout_no_wrap(errors.to_string(), font.clone(), error_color);
    let warnings = ui
        .painter()
        .layout_no_wrap(warnings.to_string(), font, warning_color);
    let width = 6.0 + 16.0 + errors.size().x + 10.0 + 16.0 + warnings.size().x + 6.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Problemy"));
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

pub(super) fn paint_small_icon(ui: &mut Ui, atlas: Option<&egui::TextureHandle>, icon: usize) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    paint_icon(ui, atlas, icon, rect.center(), 13.0, pal().muted);
}

fn paint_clipped(ui: &Ui, rect: egui::Rect, inset: f32, text: &str, font: FontId, color: Color32) {
    let clip = egui::Rect::from_min_max(rect.min, rect.max - egui::vec2(4.0, 0.0))
        .intersect(ui.clip_rect());
    ui.painter().with_clip_rect(clip).text(
        egui::pos2(rect.left() + inset, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
}

pub(super) struct TreeStyle<'a> {
    pub atlas: Option<&'a egui::TextureHandle>,
    pub depth: usize,
}

impl TreeStyle<'_> {
    fn row(ui: &mut Ui, selected: bool, label: &str) -> (egui::Rect, egui::Response) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 29.0), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
        });
        if selected || response.hovered() {
            ui.painter()
                .rect_filled(rect, 7.0, if selected { pal().active } else { pal().card });
        }
        (rect, response.on_hover_text(label))
    }

    pub fn folder(&self, ui: &mut Ui, label: &str, expanded: bool) -> egui::Response {
        let (rect, response) = Self::row(ui, false, label);
        let x = rect.left() + 12.0 + self.depth.min(12) as f32 * 15.0;
        let y = rect.center().y;
        let points = if expanded {
            [[-2.5, -1.0], [0.0, 1.5], [2.5, -1.0]]
        } else {
            [[-1.0, -2.5], [1.5, 0.0], [-1.0, 2.5]]
        };
        ui.painter().add(egui::Shape::line(
            points
                .into_iter()
                .map(|point| egui::pos2(x + point[0], y + point[1]))
                .collect(),
            Stroke::new(1.0_f32, pal().muted),
        ));
        paint_icon(
            ui,
            self.atlas,
            8,
            egui::pos2(x + 19.0, y),
            14.0,
            pal().muted,
        );
        paint_clipped(
            ui,
            rect,
            x + 33.0 - rect.left(),
            label,
            FontId::proportional(13.0),
            pal().ink,
        );
        response
    }

    pub fn file(
        &self,
        ui: &mut Ui,
        path: &Path,
        label: &str,
        selected: bool,
        mark: Option<char>,
    ) -> egui::Response {
        let (rect, response) = Self::row(ui, selected, label);
        if let Some(mark) = mark {
            ui.painter().text(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                mark,
                FontId::monospace(11.0),
                git::mark_color(mark),
            );
        }
        let x = 14.0 + self.depth.min(12) as f32 * 15.0;
        let (badge, color) = file_badge(path);
        paint_clipped(ui, rect, x, badge, FontId::monospace(10.0), color);
        paint_clipped(
            ui,
            rect,
            x + 26.0,
            label,
            FontId::proportional(13.0),
            pal().ink,
        );
        response
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    use serde_json::json;
    use std::io;

    #[test]
    fn keyboard_can_choose_a_completion_beyond_the_visible_rows() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::write(project.path().join("main.rs"), "sy")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(Path::new("main.rs"));
        app.tabs[0].cursor = 2;
        app.completions = (0..12)
            .map(|index| json!({"label": format!("symbol{index}"), "kind": 3}))
            .collect();
        let editor = editor_id(
            app.workspace.as_ref().map(Workspace::root),
            Path::new("main.rs"),
        );

        for key in [Key::ArrowUp, Key::Enter] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 580.0),
                )),
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                ctx.memory_mut(|memory| memory.request_focus(editor));
                app.shortcuts(ctx);
                app.language_popup(ctx, egui::pos2(200.0, 200.0));
            });
            if key == Key::ArrowUp {
                assert_eq!(app.completion_index, 11);
            }
        }

        assert_eq!(app.tabs[0].text, "symbol11");
        assert!(app.completions.is_empty(), "{:?}", app.completions);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn language_names_follow_the_mockup() {
        for (path, expected) in [
            ("src/Search.php", "PHP"),
            ("src/main.rs", "Rust"),
            ("web/App.tsx", "TypeScript JSX"),
            ("queries/products.es", "Elasticsearch DSL"),
            ("Makefile", "Makefile"),
            ("notes", "Tekst"),
            ("data.csv", "CSV"),
        ] {
            assert_eq!(language_name(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn problems_are_split_into_errors_and_warnings() {
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        let uri = url::Url::parse("file:///tmp/a.php").unwrap();
        editor.diagnostics.insert(
            uri,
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

enum MakeAction {
    Run(String),
    Open(usize),
}

struct TabActions {
    select: Option<usize>,
    close: Option<usize>,
    search: bool,
    tool_select: Option<tools::Tool>,
    tool_close: Option<tools::Tool>,
}

/// A non-negative screen measure, such as rows that fit, as a whole count.
/// Negative values and NaN become 0; fractions are dropped.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to zero or more; screen measures stay far below usize::MAX"
)]
pub fn whole(value: f32) -> usize {
    value.max(0.0) as usize
}
