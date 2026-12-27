use crate::chrome::paint_icon;
use crate::{
    App, Context, FontId, Path, RichText, RunTarget, Stroke, Ui, bar, caption, chrome, name, pal,
    runs, welcome,
};

impl App {
    pub(crate) fn titlebar(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        egui::Panel::top("title")
            .exact_size(chrome::TITLE_BAR_HEIGHT)
            .frame(bar(pal().chrome))
            .show(root, |ui| {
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
                    let screen = ctx.content_rect();
                    let actions_width = if self.workspace.is_some() {
                        302.0
                    } else {
                        35.0
                    };
                    let window_controls = if chrome::custom_frame() { 150.0 } else { 0.0 };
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
                        // The space left between the search box and the run picker moves the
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
                ui.close();
                self.pick_project(ctx);
            }
            if ui.button(t!("titlebar.project.close")).clicked() {
                ui.close();
                self.close_project();
            }
            if !self.recent.is_empty() {
                ui.separator();
                caption(ui, &t!("titlebar.project.recent"));
            }
            for path in self.recent.clone() {
                if recent_project(ui, &path).clicked() {
                    ui.close();
                    self.open_project(&path, ctx);
                }
            }
            ui.separator();
            ui.hyperlink_to(t!("titlebar.project.community"), welcome::COMMUNITY_URL);
        });
    }

    /// Window controls and, with a project, shelves and run controls.
    fn title_actions(&self, ui: &mut Ui, ctx: &Context) -> Option<TopAction> {
        let mut action = None;
        chrome::windows_controls(ui, ctx);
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
            action = Some(TopAction::Run(RunTarget::Configured(self.task)));
        }
        if let Some(picked) = run_picker(ui, self) {
            action = Some(picked);
        }
        action
    }

    fn top_action(&mut self, action: TopAction, ctx: &Context) {
        match action {
            TopAction::Run(target) => self.launch_config(target, ctx),
            TopAction::Stop => self.execution.stop(),
            TopAction::Select(index) => self.choose_run(index),
            TopAction::EditRuns => self.open_run_editor(),
            TopAction::Detect => {
                self.detect_soon();
                ctx.request_repaint();
            }
            TopAction::Shelves => self.open_shelves(),
            TopAction::RunAndFix => self.fix_current_run(true, ctx),
        }
    }
}

/// Characters of a recent project's location that fit in the menu.
const LOCATION_LENGTH: usize = 44;

/// A recent project in the menu: its name and, below it, the folder it is in.
fn recent_project(ui: &mut Ui, path: &Path) -> egui::Response {
    let mut text = egui::text::LayoutJob::default();
    let mut line = |line: &str, size, color| {
        text.append(
            line,
            0.0,
            egui::TextFormat::simple(FontId::proportional(size), color),
        );
    };
    line(&name(path), 13.5, pal().ink);
    if let Some(folder) = path.parent() {
        let home = std::env::home_dir();
        let location = short_location(folder, home.as_deref(), LOCATION_LENGTH);
        line(&format!("\n{location}"), 11.5, pal().muted);
    }
    ui.add(egui::Button::new(text).min_size(egui::vec2(0.0, 42.0)))
        .on_hover_text(welcome::display_path(path))
}

/// A folder in at most `limit` characters: `~` stands for the home folder, and a long path
/// keeps its end, which tells projects apart.
fn short_location(folder: &Path, home: Option<&Path>, limit: usize) -> String {
    let location = match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => welcome::display_path(&Path::new("~").join(rest)),
        None => welcome::display_path(folder),
    };
    let length = location.chars().count();
    if length <= limit {
        return location;
    }
    let end: String = location.chars().skip(length + 1 - limit).collect();
    // Start at a whole folder name, unless one name alone is too long.
    let start = end.find(std::path::is_separator).unwrap_or(0);
    format!("…{}", &end[start..])
}

#[derive(Clone, Copy)]
enum TopAction {
    Shelves,
    Run(RunTarget),
    RunAndFix,
    Stop,
    Select(usize),
    EditRuns,
    /// The list of configurations was opened.
    Detect,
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
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t!("titlebar.search")));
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

fn run_picker(ui: &mut Ui, app: &App) -> Option<TopAction> {
    let workspace = app.workspace.as_ref()?;
    let task = app.task;
    let mut action = None;
    let none = t!("titlebar.run.none");
    let selected = workspace
        .runs
        .get(task)
        .map_or(&*none, |config| config.name.as_str());
    let picker = chrome::picker(ui, "run-configuration", 160.0, selected, None, |ui| {
        let idle = app.execution.active.is_none();
        if let Some(tab) = app.active.and_then(|i| app.tabs.get(i))
            && let Some(config) = runs::script(&tab.relative)
        {
            let saved = !tab.dirty() && !tab.saving();
            let label = t!("titlebar.run.file", file = config.name);
            let mut response = ui.add_enabled(idle && saved, egui::Button::new(label));
            if !saved {
                response = response.on_disabled_hover_text(t!("titlebar.run.save_first"));
            }
            if response.clicked() {
                action = Some(TopAction::Run(RunTarget::ActiveFile));
            }
            ui.separator();
        }
        let own = workspace.settings.run_configurations.len();
        for (index, config) in workspace.runs.iter().enumerate() {
            // What the person saved, then what the project has.
            if index == own && own > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                let label = t!("titlebar.run.once", name = config.name);
                if chrome::run_button(ui, &label, idle).clicked() {
                    action = Some(TopAction::Run(RunTarget::Configured(index)));
                }
                if ui
                    .selectable_label(task == index, &config.name)
                    .on_hover_text(format!("{} {}", config.program, config.args))
                    .clicked()
                {
                    action = Some(TopAction::Select(index));
                }
            });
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
    if picker.clicked() {
        action = action.or(Some(TopAction::Detect));
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    #[test]
    fn a_location_is_short_and_keeps_its_end() {
        let home = Path::new("home").join("me");
        let short = |folder: &Path, limit| short_location(folder, Some(&home), limit);
        let shown = |parts: &[&str]| parts.join(std::path::MAIN_SEPARATOR_STR);

        assert_eq!(short(&home, 20), "~");
        assert_eq!(short(&home.join("code"), 20), shown(&["~", "code"]));
        assert_eq!(short(Path::new("srv"), 20), "srv");
        let deep = home.join("a-long-folder").join("client").join("web");
        assert_eq!(short(&deep, 14), shown(&["…", "client", "web"]));
        assert_eq!(short(&home.join("ąęółżźćń-długa"), 6), "…długa");
    }

    #[test]
    fn run_file_refuses_unsaved_edits() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let path = std::path::Path::new("demo.py");
        std::fs::write(project.path().join(path), "print(1)")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(path);
        app.tabs[0].text.push(' ');
        app.top_action(TopAction::Run(RunTarget::ActiveFile), &ctx);
        assert!(app.execution.active.is_none());
        Ok(())
    }

    #[test]
    fn run_picker_opens_without_an_environment_picker() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.environment = "Staging".into();
        let mut frame = |events| {
            ctx.run_ui_quiet(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| app.titlebar(ui),
            )
        };
        let idle = frame(Vec::new());
        let label = |output: &egui::FullOutput, value: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == value => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
        };
        assert!(label(&idle, "Staging").is_none());
        assert!(
            label(&idle, &t!("titlebar.run.edit")).is_none(),
            "the picker starts closed"
        );
        let pos = label(&idle, &t!("titlebar.run.none")).expect("run picker");
        for pressed in [true, false] {
            let _ = frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        let menu = frame(Vec::new());
        assert!(label(&menu, &t!("titlebar.run.edit")).is_some());
        for pressed in [true, false] {
            let _ = frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        let closed = frame(Vec::new());
        assert!(
            label(&closed, &t!("titlebar.run.edit")).is_none(),
            "a second click closes it"
        );
        Ok(())
    }
}
