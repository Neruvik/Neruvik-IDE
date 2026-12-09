use crate::chrome::paint_icon;
use crate::{
    caption, chrome, name, pal, panel, welcome, App, Color32, Context, FontId, RichText, Stroke,
    Ui, Workspace,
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
                    ui.label(RichText::new("Neruvik").strong().size(17.0));
                    ui.label(RichText::new("IDE").size(11.0).color(pal().muted));
                    ui.separator();
                    self.project_menu(ui, ctx);
                    let screen = ctx.screen_rect();
                    let actions_width = if self.workspace.is_some() {
                        414.0
                    } else {
                        35.0
                    };
                    let window_controls = if cfg!(windows) { 150.0 } else { 0.0 };
                    let search_end = screen.right() - actions_width - window_controls;
                    let left = ui.cursor().left();
                    let width = (screen.width() * 0.30)
                        .clamp(170.0, 358.0)
                        .min((search_end - left - 12.0).max(34.0));
                    let start = (screen.center().x - width / 2.0).min(search_end - width - 12.0);
                    drag_area(ui, ctx, start - left);
                    if search_box(ui, self.icon_atlas.as_ref(), width) {
                        self.palette.open = true;
                        self.palette.focus = true;
                    }
                    let mut action = None;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        action = self.title_actions(ui, ctx);
                        // The space left between the search box and the pickers moves the
                        // window too.
                        drag_area(ui, ctx, ui.available_width() - 4.0);
                    });
                    if let Some(action) = action {
                        self.top_action(action, ctx);
                    }
                });
            });
    }

    fn project_menu(&mut self, ui: &mut Ui, ctx: &Context) {
        let title = self.workspace.as_ref().map_or_else(
            || t!("titlebar.project.default").into_owned(),
            |w| name(w.root()),
        );
        ui.menu_button(title, |ui| {
            if ui.button(t!("titlebar.project.open_folder")).clicked() {
                ui.close_menu();
                self.pick_project(ctx);
            }
            if ui.button(t!("titlebar.project.close")).clicked() {
                ui.close_menu();
                self.close_project();
            }
            if !self.recent.is_empty() {
                ui.separator();
                caption(ui, &t!("titlebar.project.recent"));
            }
            for path in self.recent.clone() {
                if ui.button(welcome::display_path(&path)).clicked() {
                    ui.close_menu();
                    self.open_project(&path, ctx);
                }
            }
            ui.separator();
            ui.hyperlink_to(t!("titlebar.project.community"), welcome::COMMUNITY_URL);
        });
    }

    /// Window controls, the agent toggle and, with a project, shelves, run and environment.
    fn title_actions(&self, ui: &mut Ui, ctx: &Context) -> Option<TopAction> {
        let mut action = None;
        chrome::windows_controls(ui, ctx);
        if chrome::icon_button(ui, self.icon_atlas.as_ref(), 7, "Agent", self.agent).clicked() {
            action = Some(TopAction::ToggleAgent);
        }
        let workspace = self.workspace.as_ref()?;
        if chrome::shelf_button(ui, &t!("titlebar.shelves.tooltip")).clicked() {
            action = Some(TopAction::Shelves);
        }
        if chrome::settings_button(ui, &t!("titlebar.run.edit_tooltip")).clicked() {
            action = Some(TopAction::EditRuns);
        }
        if self.execution.active.is_some() {
            if chrome::stop_button(ui, &t!("common.stop")).clicked() {
                action = Some(TopAction::Stop);
            }
        } else if chrome::run_button(
            ui,
            &t!("titlebar.run.tooltip"),
            workspace.runs.get(self.task).is_some(),
        )
        .clicked()
        {
            action = Some(TopAction::Run);
        }
        if let Some(picked) = run_picker(ui, workspace, self.task) {
            action = Some(picked);
        }
        ui.add_space(4.0);
        if let Some(picked) = environment_picker(ui, workspace, &self.environment) {
            action = Some(picked);
        }
        action
    }

    fn top_action(&mut self, action: TopAction, ctx: &Context) {
        match action {
            TopAction::ToggleAgent => self.agent = !self.agent,
            TopAction::Run => self.run_task(ctx),
            TopAction::Stop => self.execution.stop(),
            TopAction::Select(index) => {
                self.task = index;
                self.persist_session();
            }
            TopAction::Environment(name) => {
                self.environment = name;
                self.persist_session();
            }
            TopAction::EditRuns => self.open_run_editor(),
            TopAction::Shelves => self.open_shelves(),
            TopAction::RunAndFix => self.fix_current_run(true, ctx),
        }
    }
}

enum TopAction {
    ToggleAgent,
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

/// Empty title bar space that moves the window, and maximizes it on a double click.
fn drag_area(ui: &mut Ui, ctx: &Context, width: f32) {
    if width <= 0.0 {
        return;
    }
    let (_, drag) = ui.allocate_exact_size(egui::vec2(width, 33.0), egui::Sense::click_and_drag());
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
}

/// The "search everywhere" field that opens the palette; true when clicked.
fn search_box(ui: &mut Ui, atlas: Option<&egui::TextureHandle>, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 33.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t!("titlebar.search"))
    });
    let hovered = response.hovered();
    let border = if response.has_focus() {
        pal().accent
    } else if hovered {
        pal().accent_line
    } else {
        pal().line
    };
    ui.painter().rect(
        rect,
        12,
        if hovered { pal().side } else { pal().base },
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    paint_icon(
        ui,
        atlas,
        1,
        egui::pos2(rect.left() + 19.0, rect.center().y),
        14.0,
        pal().muted,
    );
    if width >= 176.0 {
        ui.painter().text(
            egui::pos2(rect.left() + 36.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            t!("titlebar.search"),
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
    }
    response.on_hover_text(t!("titlebar.search")).clicked()
}

fn run_picker(ui: &mut Ui, workspace: &Workspace, task: usize) -> Option<TopAction> {
    let mut action = None;
    let none = t!("titlebar.run.none");
    let selected = workspace
        .runs
        .get(task)
        .map_or(&*none, |config| config.name.as_str());
    chrome::picker(ui, "run-configuration", 160.0, selected, None, |ui| {
        for (index, config) in workspace.runs.iter().enumerate() {
            if ui.selectable_label(task == index, &config.name).clicked() {
                action = Some(TopAction::Select(index));
            }
        }
        if !workspace.runs.is_empty() {
            ui.separator();
            if ui
                .selectable_label(false, t!("titlebar.run.fix"))
                .on_hover_text(t!("titlebar.run.fix_tooltip"))
                .clicked()
            {
                action = Some(TopAction::RunAndFix);
            }
        }
        if ui
            .selectable_label(false, t!("titlebar.run.edit"))
            .clicked()
        {
            action = Some(TopAction::EditRuns);
        }
    })
    .on_hover_text(t!("titlebar.run.config_tooltip"));
    action
}

fn environment_picker(ui: &mut Ui, workspace: &Workspace, current: &str) -> Option<TopAction> {
    let mut action = None;
    let names = workspace.settings.environment_names();
    chrome::picker(
        ui,
        "environment",
        104.0,
        current,
        Some(environment_color(current, &names)),
        |ui| {
            for name in &names {
                let row = ui.selectable_label(current == name, format!("     {name}"));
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
    .on_hover_text(t!("titlebar.environment.tooltip"));
    action
}
