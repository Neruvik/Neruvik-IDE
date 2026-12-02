use crate::chrome::paint_icon;
use crate::{
    caption, chrome, name, pal, panel, welcome, App, Color32, Context, FontId, RichText, Stroke,
};

impl App {
    pub(crate) fn titlebar(&mut self, ctx: &Context) {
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
