use super::*;

impl App {
    pub(super) fn titlebar(&mut self, ctx: &Context) {
        egui::TopBottomPanel::top("title")
            .exact_height(53.0)
            .frame(panel(CHROME))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(6.0);
                    chrome::window_buttons(ui, ctx);
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::vec2(23.0, 23.0)));
                    }
                    ui.label(RichText::new("Kern").strong().size(17.0));
                    ui.label(RichText::new("IDE").size(11.0).color(MUTED));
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
                            if !self.recent.is_empty() {
                                ui.separator();
                                caption(ui, "OSTATNIE PROJEKTY");
                            }
                            for path in self.recent.clone() {
                                if ui.button(path.display().to_string()).clicked() {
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
                    let hover = if response.hovered() { SIDE } else { BASE };
                    ui.painter().rect(
                        rect,
                        11.0,
                        hover,
                        Stroke::new(1.0_f32, LINE),
                        egui::StrokeKind::Inside,
                    );
                    paint_icon(
                        ui,
                        self.icon_atlas.as_ref(),
                        1,
                        egui::pos2(rect.left() + 19.0, rect.center().y),
                        14.0,
                        MUTED,
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 36.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Szukaj wszędzie",
                        FontId::proportional(13.0),
                        MUTED,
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
                        MUTED,
                    );
                    if response.clicked() {
                        self.palette = true;
                        self.palette_focus = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if chrome::icon_button(ui, self.icon_atlas.as_ref(), 7, "Agent", self.agent)
                            .clicked()
                        {
                            self.agent = !self.agent;
                        }
                        if let Some(workspace) = &self.workspace {
                            if self.task_job.is_some() {
                                if ui.button("■ Zatrzymaj").clicked() {
                                    self.task_job = None;
                                    self.task_log.push_str("\nPrzerwano.\n");
                                }
                            } else if let Some(task) = workspace.tasks.get(self.task) {
                                if chrome::icon_button(
                                    ui,
                                    self.icon_atlas.as_ref(),
                                    10,
                                    "Uruchom zadanie w projekcie",
                                    false,
                                )
                                .clicked()
                                {
                                    self.task_log = format!("{}\n", task.label);
                                    self.task_job = Some(task.run(None, ctx));
                                    self.dock = Some(Dock::Output);
                                }
                            }
                            if !workspace.tasks.is_empty() {
                                egui::ComboBox::from_id_salt("tasks")
                                    .width(120.0)
                                    .selected_text(
                                        workspace
                                            .tasks
                                            .get(self.task)
                                            .map_or("Uruchom", |task| task.label.as_str()),
                                    )
                                    .show_ui(ui, |ui| {
                                        for (index, task) in workspace.tasks.iter().enumerate() {
                                            ui.selectable_value(&mut self.task, index, &task.label);
                                        }
                                    });
                            }
                        }
                    });
                });
            });
    }

    pub(super) fn statusbar(&mut self, ctx: &Context) {
        egui::TopBottomPanel::bottom("status")
            .exact_height(31.0)
            .frame(panel(CHROME))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    if let Some(workspace) = &self.workspace {
                        paint_small_icon(ui, self.icon_atlas.as_ref(), 8);
                        ui.label(
                            RichText::new(name(workspace.root()))
                                .size(12.0)
                                .color(MUTED),
                        );
                        ui.separator();
                    }
                    let problems = self.diagnostics.values().map(Vec::len).sum::<usize>();
                    if ui.small_button(format!("Problemy {problems}")).clicked() {
                        self.dock = Some(Dock::Problems);
                    }
                    ui.label(RichText::new(&self.status).small().color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(tab) = self.active.map(|index| &self.tabs[index]) {
                            let position = language::position(&tab.text, tab.cursor);
                            ui.small("UTF-8");
                            ui.small(format!("{}:{}", position.line + 1, position.character + 1));
                            ui.small(language::server(&tab.relative).map_or_else(
                                || {
                                    tab.relative
                                        .extension()
                                        .and_then(|ext| ext.to_str())
                                        .unwrap_or("Tekst")
                                },
                                |(lang, _)| lang,
                            ));
                        }
                    });
                });
            });
    }

    pub(super) fn rail(&mut self, ctx: &Context) {
        egui::SidePanel::left("rail")
            .exact_width(77.0)
            .resizable(false)
            .frame(panel(RAIL))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    for (page, icon, label) in [
                        (Sidebar::Project, 0, "Projekt"),
                        (Sidebar::Search, 1, "Szukaj"),
                        (Sidebar::Plugins, 3, "Wtyczki"),
                        (Sidebar::Scratches, 9, "Scratche"),
                    ] {
                        if rail_button(
                            ui,
                            self.icon_atlas.as_ref(),
                            icon,
                            label,
                            self.sidebar_open && self.sidebar == page,
                        ) {
                            self.sidebar_open = !self.sidebar_open || self.sidebar != page;
                            self.sidebar = page;
                        }
                    }
                    ui.separator();
                    for (dock, icon, label) in [
                        (Dock::Output, 4, "Terminal"),
                        (Dock::Usages, 5, "Użycia"),
                        (Dock::Problems, 6, "Problemy"),
                    ] {
                        if rail_button(
                            ui,
                            self.icon_atlas.as_ref(),
                            icon,
                            label,
                            self.dock == Some(dock),
                        ) {
                            self.dock = (self.dock != Some(dock)).then_some(dock);
                        }
                    }
                    if rail_button(ui, self.icon_atlas.as_ref(), 2, "Git", false) {
                        if let Some(workspace) = &self.workspace {
                            if self.task_job.is_none() {
                                self.task_log.clear();
                                self.task_job = Some(workspace::git(workspace.root(), false, ctx));
                                self.dock = Some(Dock::Output);
                            }
                        }
                    }
                });
            });
    }

    pub(super) fn project_sidebar(&mut self, ctx: &Context) {
        egui::SidePanel::left("project")
            .default_width((ctx.screen_rect().width() * 0.174).clamp(224.0, 260.0))
            .width_range(212.0..=420.0)
            .frame(
                Frame::new()
                    .fill(SIDE)
                    .inner_margin(9.0)
                    .stroke(Stroke::new(1.0_f32, LINE)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                match self.sidebar {
                    Sidebar::Project => self.project_tree(ui, ctx),
                    Sidebar::Search => {
                        caption(ui, "SZUKAJ PLIKÓW");
                        if let Some(path) = self.file_search(ui) {
                            self.open_tab(&path);
                        }
                    }
                    Sidebar::Plugins => self.plugin_panel(ui),
                    Sidebar::Scratches => self.scratch_panel(ui),
                }
            });
    }

    fn project_tree(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Projekt").strong().size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::icon_button(
                    ui,
                    self.icon_atlas.as_ref(),
                    0,
                    "Ukryj panel projektu",
                    false,
                )
                .clicked()
                {
                    self.sidebar_open = false;
                }
                if chrome::icon_button(ui, self.icon_atlas.as_ref(), 1, "Wyszukaj plik", false)
                    .clicked()
                {
                    self.palette = true;
                    self.palette_focus = true;
                }
            });
        });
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
        ui.painter().rect_filled(card, 8.0, chrome::CARD);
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
        ui.painter().rect_filled(token, 6.0, chrome::ACTIVE);
        ui.painter().text(
            token.center(),
            egui::Align2::CENTER_CENTER,
            badge,
            FontId::monospace(11.0),
            ACCENT,
        );
        paint_clipped(
            ui,
            card,
            37.0,
            &label,
            FontId::proportional(14.0),
            chrome::INK,
        );
        let mut refresh = false;
        response.context_menu(|ui| {
            if ui.button("Odśwież pliki").clicked() {
                refresh = true;
                ui.close_menu();
            }
            if ui.button("Przejdź do scratchy").clicked() {
                self.sidebar = Sidebar::Scratches;
                ui.close_menu();
            }
        });
        ui.add_space(6.0);
        let current = self.active.map(|index| self.tabs[index].relative.as_path());
        let open = egui::ScrollArea::vertical()
            .id_salt(workspace.root())
            .show(ui, |ui| {
                if workspace.indexing.is_some() {
                    ui.spinner();
                }
                workspace
                    .tree
                    .show(ui, current, Path::new(""), self.icon_atlas.as_ref())
            })
            .inner;
        if refresh {
            if let Some(workspace) = &mut self.workspace {
                workspace.refresh(ctx);
            }
        }
        if let Some(path) = open {
            self.open_tab(&path);
        }
    }

    fn scratch_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Scratche").strong().size(14.0));
            if self.workspace.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chrome::icon_button(ui, self.icon_atlas.as_ref(), 9, "Nowy scratch", false)
                        .clicked()
                    {
                        self.scratch_dialog = true;
                    }
                });
            }
        });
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
                        .file(ui, &path, &label, current == Some(&path))
                        .clicked()
                        .then_some(path)
                })
            })
            .inner;
        if let Some(path) = open {
            self.open_tab(&path);
        }
    }

    fn file_search(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let input = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Nazwa pliku lub ścieżka")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.palette_focus) {
            input.request_focus();
        }
        let enter = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let query = self.query.to_lowercase();
        let workspace = self.workspace.as_ref()?;
        let mut matches: Vec<_> = workspace
            .files
            .iter()
            .filter(|path| path.to_string_lossy().to_lowercase().contains(&query))
            .collect();
        matches.sort_by_cached_key(|path| {
            (
                !name(path).to_lowercase().starts_with(&query),
                path.components().count(),
            )
        });
        if enter {
            return matches.first().map(|path| (*path).clone());
        }
        let mut open = None;
        egui::ScrollArea::vertical()
            .max_height(380.0)
            .show(ui, |ui| {
                if matches.is_empty() && workspace.indexing.is_none() {
                    ui.label("Brak wyników");
                }
                for path in matches.into_iter().take(100) {
                    if ui
                        .selectable_label(false, file_label(path, &path.display().to_string()))
                        .clicked()
                    {
                        open = Some(path.clone());
                    }
                }
            });
        open
    }

    fn plugin_panel(&mut self, ui: &mut Ui) {
        caption(ui, "WTYCZKI PROJEKTU");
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
            workspace.tasks =
                workspace::tasks(workspace.root(), &workspace.plugins, &workspace.settings);
            self.task = 0;
        }
    }

    pub(super) fn agent_panel(&mut self, ctx: &Context) {
        egui::SidePanel::right("agent")
            .default_width((ctx.screen_rect().width() * 0.234).clamp(292.0, 360.0))
            .width_range(285.0..=550.0)
            .frame(panel(chrome::AGENT))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (icon, _) =
                        ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(icon, 13.0, Color32::from_rgb(52, 61, 105));
                    paint_icon(ui, self.icon_atlas.as_ref(), 7, icon.center(), 15.0, ACCENT);
                    ui.label(RichText::new("Agent").strong().size(15.0));
                    ui.label("Codex");
                });
                ui.separator();
                egui::TopBottomPanel::bottom("agent-input").show_inside(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.prompt)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .hint_text("Opisz zadanie lub zapytaj o kod…"),
                    );
                    ui.checkbox(&mut self.include_selection, "Dołącz zaznaczenie edytora");
                    ui.horizontal(|ui| {
                        if self.agent_job.is_some() {
                            if ui.button("Przerwij").clicked() {
                                self.agent_job = None;
                                self.agent_log.push_str("\nPrzerwano.\n");
                            }
                        } else if ui
                            .add_enabled(
                                !self.prompt.trim().is_empty() && self.workspace.is_some(),
                                egui::Button::new("Wyślij do Codex"),
                            )
                            .clicked()
                        {
                            if let Some(workspace) = &self.workspace {
                                let mut prompt = std::mem::take(&mut self.prompt);
                                if self.include_selection {
                                    if let Some(tab) = self.active.map(|index| &self.tabs[index]) {
                                        let state = egui::TextEdit::load_state(
                                            ctx,
                                            editor_id(Some(workspace.root()), &tab.relative),
                                        );
                                        if let Some(range) =
                                            state.and_then(|state| state.cursor.char_range())
                                        {
                                            let [start, end] = range.sorted();
                                            let text = &tab.text[byte_at(&tab.text, start.index)
                                                ..byte_at(&tab.text, end.index)];
                                            prompt.push_str(&format!(
                                                "\n\nZaznaczenie z {}:\n{text}",
                                                tab.relative.display()
                                            ));
                                        }
                                    }
                                }
                                self.agent_log.push_str(&format!("Ty\n{prompt}\n\nCodex\n"));
                                self.agent_job =
                                    Some(workspace::ask(workspace.root(), prompt, ctx));
                            }
                        }
                        ui.small("Tylko odczyt");
                    });
                });
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(&self.agent_log).selectable(true).wrap());
                    });
            });
    }

    fn result_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut open = None;
        egui::TopBottomPanel::bottom("dock")
            .default_height(216.0)
            .min_height(100.0)
            .resizable(true)
            .frame(Frame::new().fill(chrome::TERMINAL))
            .show_inside(ui, |ui| {
                let header = Frame::new().fill(chrome::PANEL).show(ui, |ui| {
                    let atlas = self.icon_atlas.as_ref();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(7.0);
                        for (dock, icon, label) in [
                            (Dock::Output, 4, "Terminal"),
                            (Dock::Problems, 6, "Problemy"),
                            (Dock::Usages, 5, "Użycia"),
                        ] {
                            if chrome::tab(ui, atlas, Some(icon), label, self.dock == Some(dock))
                                .clicked()
                            {
                                self.dock = Some(dock);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(7.0);
                            if chrome::icon_button(ui, atlas, 11, "Zamknij panel", false).clicked()
                            {
                                self.dock = None;
                            }
                            if self.dock == Some(Dock::Output)
                                && self.task_job.is_none()
                                && chrome::icon_button(ui, atlas, 2, "Git diff", false).clicked()
                            {
                                if let Some(workspace) = &self.workspace {
                                    self.task_log.clear();
                                    self.task_job =
                                        Some(workspace::git(workspace.root(), true, ctx));
                                }
                            }
                        });
                    });
                });
                chrome::bottom_border(ui, header.response.rect, LINE);
                Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        if self.dock == Some(Dock::Output) {
                            if let Some(workspace) = &self.workspace {
                                egui::TopBottomPanel::bottom("command-line").show_inside(
                                    ui,
                                    |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("›").color(ACCENT));
                                            let input = ui.add_enabled(
                                                self.task_job.is_none(),
                                                egui::TextEdit::singleline(&mut self.command_line)
                                                    .hint_text("Wpisz polecenie…")
                                                    .desired_width(
                                                        (ui.available_width() - 112.0).max(85.0),
                                                    ),
                                            );
                                            if self.task_job.is_some() {
                                                if ui.small_button("Zatrzymaj").clicked() {
                                                    self.task_job = None;
                                                    self.task_log.push_str("\nPrzerwano.\n");
                                                }
                                            } else {
                                                let button = ui.small_button("Uruchom").clicked();
                                                let enter = input.lost_focus()
                                                    && ui.input(|input| {
                                                        input.key_pressed(Key::Enter)
                                                    });
                                                if (button || enter)
                                                    && !self.command_line.trim().is_empty()
                                                {
                                                    let line =
                                                        std::mem::take(&mut self.command_line);
                                                    self.task_log
                                                        .push_str(&format!("\n› {line}\n"));
                                                    self.task_job = Some(workspace::terminal(
                                                        workspace.root(),
                                                        &line,
                                                        ctx,
                                                    ));
                                                }
                                            }
                                        });
                                    },
                                );
                            }
                        }
                        egui::ScrollArea::vertical()
                            .stick_to_bottom(self.dock == Some(Dock::Output))
                            .show(ui, |ui| match self.dock {
                                Some(Dock::Output) => {
                                    if self.task_job.is_some() {
                                        ui.spinner();
                                    }
                                    ui.add(
                                        egui::Label::new(RichText::new(&self.task_log).monospace())
                                            .selectable(true)
                                            .wrap(),
                                    );
                                }
                                Some(Dock::Usages) => {
                                    if self.usages.is_empty() {
                                        ui.label(
                                    "Brak lokalizacji. Kliknij symbol i wybierz Pokaż użycia.",
                                );
                                    }
                                    for location in &self.usages {
                                        if self.location_row(ui, location, "") {
                                            open = Some(location.clone());
                                        }
                                    }
                                }
                                Some(Dock::Problems) => {
                                    if self.diagnostics.values().all(Vec::is_empty) {
                                        ui.label("Serwery językowe nie zgłosiły problemów.");
                                    }
                                    for (uri, diagnostics) in &self.diagnostics {
                                        for diagnostic in diagnostics {
                                            if let Ok(range) =
                                                serde_json::from_value(diagnostic["range"].clone())
                                            {
                                                let location = Location {
                                                    uri: uri.clone(),
                                                    range,
                                                };
                                                if self.location_row(
                                                    ui,
                                                    &location,
                                                    diagnostic["message"]
                                                        .as_str()
                                                        .unwrap_or_default(),
                                                ) {
                                                    open = Some(location);
                                                }
                                            }
                                        }
                                    }
                                }
                                None => {}
                            });
                    });
            });
        if let Some(location) = open {
            self.navigate(location);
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

fn editor_id(root: Option<&Path>, path: &Path) -> egui::Id {
    egui::Id::new(("document", root, path))
}

impl App {
    pub(super) fn workbench(&mut self, ctx: &Context) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BASE))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if self.dock.is_some() {
                    self.result_panel(ui, ctx);
                }
                if self.tabs.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("◈").size(46.0).color(ACCENT));
                            if ui
                                .button(if self.workspace.is_some() {
                                    "Szukaj plików"
                                } else {
                                    "Otwórz projekt"
                                })
                                .clicked()
                            {
                                if self.workspace.is_some() {
                                    self.palette = true;
                                    self.palette_focus = true;
                                } else {
                                    self.pick_project(ctx);
                                }
                            }
                        });
                    });
                    return;
                }

                let (select, close, search) = self.editor_tabs(ui);
                if search {
                    self.palette = true;
                    self.palette_focus = true;
                }
                if let Some(index) = select {
                    self.select(index);
                    self.persist_session();
                }
                if let Some(index) = close {
                    self.close_tab(index);
                }
                let Some(index) = self.active else {
                    return;
                };
                let mut request = self.editor_toolbar(ui, index);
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
                if let Some(jump) = jump {
                    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(jump))));
                    state.store(ctx, id);
                    tab.cursor = jump;
                }
                if std::mem::take(&mut self.focus_editor) {
                    ctx.memory_mut(|mem| mem.request_focus(id));
                }
                let mut changed = false;
                let previous_cursor = tab.cursor;
                let show_map = ui.available_width() > 425.0;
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
                                let font = FontId::monospace(14.0);
                                let row_height = 22.0;
                                let width = ui.available_width();
                                let viewport = ui.clip_rect();
                                let (gutter, _) = ui.allocate_exact_size(
                                    egui::vec2(53.0, row_height * line_count as f32 + 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().vline(
                                    gutter.right(),
                                    viewport.y_range(),
                                    Stroke::new(1.0_f32, chrome::SOFT_LINE),
                                );
                                let active_row = ui.painter().add(egui::Shape::Noop);
                                ui.add_space(2.0);
                                let mut layout = |ui: &Ui, text: &str, _: f32| {
                                    if tab.highlight.as_ref().is_none_or(|(version, job)| {
                                        *version != tab.changes || job.text != text
                                    }) {
                                        let mut job = LayoutJob {
                                            first_row_min_height: row_height,
                                            ..Default::default()
                                        };
                                        let mut highlighter = HighlightLines::new(syntax, theme);
                                        for line in LinesWithEndings::from(text) {
                                            if let Ok(parts) =
                                                highlighter.highlight_line(line, syntax_set)
                                            {
                                                for (style, part) in parts {
                                                    job.append(
                                                        part,
                                                        0.0,
                                                        TextFormat {
                                                            font_id: font.clone(),
                                                            line_height: Some(row_height),
                                                            color: syntax_color(style.foreground),
                                                            ..Default::default()
                                                        },
                                                    );
                                                }
                                            } else {
                                                job.append(
                                                    line,
                                                    0.0,
                                                    TextFormat {
                                                        font_id: font.clone(),
                                                        color: MUTED,
                                                        ..Default::default()
                                                    },
                                                );
                                            }
                                        }
                                        tab.highlight = Some((tab.changes, job));
                                    }
                                    ui.fonts(|fonts| {
                                        fonts.layout_job(
                                            tab.highlight
                                                .as_ref()
                                                .map(|(_, job)| job.clone())
                                                .unwrap_or_default(),
                                        )
                                    })
                                };
                                let output = egui::TextEdit::multiline(&mut tab.text)
                                    .id(id)
                                    .code_editor()
                                    .desired_rows(1)
                                    .desired_width((width - 56.0).max(100.0))
                                    .font(font.clone())
                                    .frame(false)
                                    .layouter(&mut layout)
                                    .show(ui);
                                let start = ((viewport.top() - output.galley_pos.y) / row_height)
                                    .floor()
                                    .max(0.0) as usize;
                                let end = (((viewport.bottom() - output.galley_pos.y) / row_height)
                                    .ceil()
                                    .max(0.0) as usize)
                                    .min(line_count);
                                let active_line = language::position(&tab.text, tab.cursor).line;
                                let top = output.galley_pos.y + row_height * active_line as f32;
                                let row = egui::Rect::from_min_max(
                                    egui::pos2(gutter.left(), top),
                                    egui::pos2(viewport.right(), top + row_height),
                                );
                                ui.painter().set(
                                    active_row,
                                    egui::Shape::rect_filled(
                                        row,
                                        0.0,
                                        Color32::from_rgb(33, 38, 58),
                                    ),
                                );
                                ui.painter().vline(
                                    gutter.left() + 9.0,
                                    (top + 4.0)..=(top + row_height - 4.0),
                                    Stroke::new(2.0_f32, ACCENT),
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
                                for line in start..end {
                                    ui.painter().text(
                                        egui::pos2(
                                            gutter.right() - 9.0,
                                            output.galley_pos.y + row_height * (line as f32 + 0.5),
                                        ),
                                        egui::Align2::RIGHT_CENTER,
                                        line + 1,
                                        font.clone(),
                                        if line == active_line { ACCENT } else { MUTED },
                                    );
                                }
                                if let Some(cursor) = output.cursor_range {
                                    tab.cursor = cursor.primary.ccursor.index;
                                }
                                changed = output.response.changed();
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
                        &tab.text,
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
                self.language_popup(ctx);
            });
    }

    fn editor_tabs(&self, ui: &mut Ui) -> (Option<usize>, Option<usize>, bool) {
        let atlas = self.icon_atlas.as_ref();
        let mut select = None;
        let mut close = None;
        let mut search = false;
        let bar = Frame::new().fill(SIDE).show(ui, |ui| {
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
                                    chrome::INK,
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
                            let active = self.active == Some(index);
                            if active || open.hovered() || dismiss.hovered() {
                                ui.painter().rect_filled(rect, 0.0, chrome::CARD);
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
                                ui.painter().rect_filled(close_rect, 5.0, chrome::HOVER);
                            }
                            let ink = if active { chrome::INK } else { MUTED };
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
                                ui.painter().circle_filled(close_rect.center(), 3.0, AMBER);
                            } else {
                                paint_icon(ui, atlas, 11, close_rect.center(), 11.0, MUTED);
                            }
                            ui.painter().vline(
                                rect.right(),
                                rect.y_range(),
                                Stroke::new(1.0_f32, chrome::SOFT_LINE),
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
                        ui.add_space(5.0);
                        search = chrome::icon_button(ui, atlas, 9, "Otwórz plik", false).clicked();
                    });
                });
        });
        chrome::bottom_border(ui, bar.response.rect, LINE);
        (select, close, search)
    }

    fn editor_toolbar(&mut self, ui: &mut Ui, index: usize) -> Option<Operation> {
        let mut request = None;
        let mut save = false;
        let mut revert = false;
        let mut attach = false;
        let tab = &self.tabs[index];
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
                                        RichText::new("Do agenta").size(12.5).strong().color(MUTED),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Dołącz zaznaczenie do zapytania Codex")
                                .clicked();
                            if chrome::tab(ui, self.icon_atlas.as_ref(), Some(5), "Użycia", false)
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
                                MUTED,
                            );
                            response.on_hover_text(&crumbs);
                        });
                    },
                );
            });
        chrome::bottom_border(ui, toolbar.response.rect, chrome::SOFT_LINE);
        if save {
            self.save();
        }
        if revert {
            self.revert();
        }
        if attach {
            self.agent = true;
            self.include_selection = true;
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

    fn language_popup(&mut self, ctx: &Context) {
        if self.completions.is_empty() && self.hover.is_none() {
            return;
        }
        let mut visible = true;
        let mut choose = None;
        egui::Window::new(if self.hover.is_some() {
            "Dokumentacja"
        } else {
            "Podpowiedzi"
        })
        .open(&mut visible)
        .id(egui::Id::new("language-popup"))
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(40.0, 40.0))
        .collapsible(false)
        .default_width(420.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    if let Some(text) = &self.hover {
                        ui.add(egui::Label::new(text).selectable(true).wrap());
                    }
                    for (index, suggestion) in self.completions.iter().enumerate() {
                        let label = suggestion["label"].as_str().unwrap_or_default();
                        let detail = suggestion["detail"].as_str().unwrap_or_default();
                        if ui
                            .selectable_label(index == 0, format!("{label}  {detail}"))
                            .clicked()
                        {
                            choose = Some(index);
                        }
                    }
                });
        });
        if !visible {
            self.reset_suggestions();
        }
        if let Some(index) = choose {
            self.insert_completion(index);
        }
    }

    pub(super) fn dialogs(&mut self, ctx: &Context) {
        if self.palette {
            let mut visible = true;
            egui::Window::new("Szukaj wszędzie")
                .open(&mut visible)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 69.0])
                .default_width(550.0)
                .collapsible(false)
                .show(ctx, |ui| {
                    if let Some(path) = self.file_search(ui) {
                        self.open_tab(&path);
                        self.palette = false;
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Otwórz projekt").clicked() {
                            self.palette = false;
                            self.pick_project(ctx);
                        }
                        if self.workspace.is_some() && ui.button("Nowy scratch").clicked() {
                            self.palette = false;
                            self.scratch_dialog = true;
                        }
                    });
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
        for (modifiers, key) in [
            (egui::Modifiers::COMMAND, Key::K),
            (egui::Modifiers::COMMAND, Key::P),
            (egui::Modifiers::COMMAND, Key::S),
            (egui::Modifiers::COMMAND, Key::F),
            (egui::Modifiers::CTRL, Key::Space),
            (egui::Modifiers::SHIFT, Key::F12),
            (egui::Modifiers::NONE, Key::F12),
            (egui::Modifiers::NONE, Key::Escape),
        ] {
            if !ctx.input_mut(|input| input.consume_key(modifiers, key)) {
                continue;
            }
            match key {
                Key::K | Key::P => {
                    self.palette = !self.palette;
                    self.palette_focus = self.palette;
                }
                Key::S => self.save(),
                Key::F => self.find_open = !self.find_open,
                Key::Space => self.request(Operation::Complete, ctx, false),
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
                    self.scratch_dialog = false;
                    self.reset_suggestions();
                }
                _ => {}
            }
        }
        if !self.completions.is_empty()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Tab))
        {
            self.insert_completion(0);
        }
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

fn minimap_view(
    ui: &mut Ui,
    rect: egui::Rect,
    text: &str,
    lines: usize,
    active: usize,
) -> Option<usize> {
    let painter = ui.painter().with_clip_rect(rect);
    let response = ui.interact(rect, ui.id().with("minimap"), egui::Sense::click());
    painter.rect_filled(rect, 0.0, BASE);
    painter.vline(rect.left(), rect.y_range(), Stroke::new(1.0_f32, LINE));
    let spacing = ((rect.height() - 20.0) / lines as f32).clamp(0.1, 3.0);
    let stride = ((1.0 / spacing).ceil() as usize).max(1);
    let top = rect.top() + 10.0;
    for (line, content) in text.lines().enumerate().step_by(stride) {
        let y = top + line as f32 * spacing;
        if y >= rect.bottom() {
            break;
        }
        let indent = (content.len() - content.trim_start().len()).min(30) as f32 * 0.5;
        let width = (content.trim().len() as f32 * 0.55).min(48.0 - indent);
        if width > 0.0 {
            let color = match content.trim_start().chars().next() {
                Some('/' | '#') => MUTED,
                Some('p' | 'f' | 'c') => AMBER,
                _ => ACCENT,
            };
            let x = rect.left() + 6.0 + indent;
            painter.hline(
                x..=x + width,
                y,
                Stroke::new(1.0_f32, color.gamma_multiply(0.47)),
            );
        }
    }
    let y = top + active as f32 * spacing;
    painter.hline(
        rect.left() + 2.0..=rect.right() - 2.0,
        y,
        Stroke::new(1.0_f32, ACCENT),
    );
    response
        .clicked()
        .then(|| response.interact_pointer_pos())
        .flatten()
        .map(|pos| (((pos.y - top) / spacing).max(0.0) as usize).min(lines - 1))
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

fn rail_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    index: usize,
    label: &str,
    selected: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(60.0, 44.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let center = egui::pos2(rect.center().x, rect.top() + 13.0);
    if selected || response.hovered() {
        let color = if selected {
            Color32::from_rgb(52, 61, 105)
        } else {
            SIDE
        };
        ui.painter().rect_filled(
            egui::Rect::from_center_size(center, egui::vec2(43.0, 26.0)),
            13.0,
            color,
        );
    }
    let ink = if selected { ACCENT } else { MUTED };
    paint_icon(ui, atlas, index, center, 16.0, ink);
    ui.painter().text(
        egui::pos2(center.x, rect.top() + 35.0),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        ink,
    );
    response.clicked()
}

fn syntax_color(color: syntect::highlighting::Color) -> Color32 {
    match (color.r, color.g, color.b) {
        (180, 142, 173) | (208, 135, 112) => AMBER,
        (191, 97, 106) => Color32::from_rgb(196, 181, 239),
        (163, 190, 140) => GREEN,
        (143, 161, 179) | (235, 203, 139) => Color32::from_rgb(168, 201, 243),
        (101, 115, 126) => Color32::from_rgb(145, 155, 174),
        _ => Color32::from_rgb(color.r, color.g, color.b),
    }
}

fn paint_small_icon(ui: &mut Ui, atlas: Option<&egui::TextureHandle>, icon: usize) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    paint_icon(ui, atlas, icon, rect.center(), 13.0, MUTED);
}

fn paint_clipped(ui: &Ui, rect: egui::Rect, inset: f32, text: &str, font: FontId, color: Color32) {
    let clip = rect.shrink2(egui::vec2(4.0, 0.0)).intersect(ui.clip_rect());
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
    fn row(&self, ui: &mut Ui, selected: bool, label: &str) -> (egui::Rect, egui::Response) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 29.0), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
        });
        if selected || response.hovered() {
            ui.painter().rect_filled(
                rect,
                7.0,
                if selected {
                    chrome::ACTIVE
                } else {
                    chrome::CARD
                },
            );
        }
        (rect, response.on_hover_text(label))
    }

    pub fn folder(&self, ui: &mut Ui, label: &str, expanded: bool) -> egui::Response {
        let (rect, response) = self.row(ui, false, label);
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
            Stroke::new(1.0_f32, MUTED),
        ));
        paint_icon(ui, self.atlas, 8, egui::pos2(x + 19.0, y), 14.0, MUTED);
        paint_clipped(
            ui,
            rect,
            x + 33.0 - rect.left(),
            label,
            FontId::proportional(13.0),
            chrome::INK,
        );
        response
    }

    pub fn file(&self, ui: &mut Ui, path: &Path, label: &str, selected: bool) -> egui::Response {
        let (rect, response) = self.row(ui, selected, label);
        let x = 14.0 + self.depth.min(12) as f32 * 15.0;
        let (badge, color) = file_badge(path);
        paint_clipped(ui, rect, x, badge, FontId::monospace(10.0), color);
        paint_clipped(
            ui,
            rect,
            x + 26.0,
            label,
            FontId::proportional(13.0),
            chrome::INK,
        );
        response
    }
}
