//! The bar at the top of the window: where the person is, the search, and what goes on.
//!
//! Its parts keep their places when a state changes: the run control grows to the left, the agent
//! has one width, and the search depends on the width of the window alone.

mod branch;
mod project;
mod run;

use super::menu_icons::MenuIcon;
use super::menu_list;
use super::parts::{self, Part, Strip};
use crate::execution::RunId;
use crate::git::branches::Kind;
use crate::theme::{control, radius, text};
use crate::{App, Context, Dock, Path, PathBuf, RunTarget, Stream, Stroke, Ui, chrome, pal};
use egui::{CornerRadius, Frame, Rect, Response, Role, Sense, StrokeKind, WidgetInfo, pos2, vec2};

/// The height of the controls in the bar.
const HEIGHT: f32 = control::TOOLBAR;
/// Between the last control and the edge of the window.
const EDGE: f32 = 10.0;
/// The least room between the search and what is beside it.
const APART: f32 = 12.0;
/// The room for the run control that the search leaves in every state of it.
const RUN_ROOM: f32 = 200.0;
/// The widths of the search: with its whole text, with a short one, and only the icon.
const SEARCH: [f32; 3] = [340.0, 220.0, 34.0];
/// The width of the agent button with its name. Longer words in another language widen it.
const AGENT: f32 = 80.0;
/// Below this room for its controls the bar shows the agent without its name.
const NARROW: f32 = 1100.0;

/// What was asked for in the bar.
enum Action {
    PickProject,
    OpenProject(PathBuf),
    CloseProject,
    Shelves,
    Push,
    Pull,
    ShowChanges,
    ShowGit,
    Checkout(String, Kind),
    NewBranch,
    PullStrategy(crate::git::PullStrategy),
    Search,
    Run(RunTarget),
    RunChosen,
    RunAndFix,
    /// Ends the runs of the chosen configuration.
    Stop,
    StopRun(RunId),
    /// Lets the agent repair what a run shows.
    Fix(RunId),
    StopFixing,
    /// Shows the output of a run.
    ShowRun(RunId),
    Select(usize),
    EditRuns,
    ShowPanel(Dock),
    /// The list of configurations was opened.
    Detect,
    Agent,
}

/// What the agent button shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentState {
    Idle,
    Working,
    /// It asks for a permission.
    Waiting,
    /// It changed this many files, which wait for a review.
    Changed(usize),
}

/// The place of a control in the bar.
fn control_at(left: f32, width: f32, bar: Rect) -> Rect {
    let top = bar.center().y - HEIGHT / 2.0;
    Rect::from_min_size(pos2(left, top), vec2(width, HEIGHT))
}

/// A control of the bar. It takes drags too, so that they do not move the window.
fn press(ui: &Ui, rect: Rect, id: &str, name: &str) -> Response {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    response
}

/// The background of a control that has none of its own.
fn quiet(ui: &Ui, response: &Response, open: bool) {
    let fill = if open || response.is_pointer_button_down_on() {
        pal().active
    } else if response.hovered() {
        pal().hover
    } else {
        return;
    };
    ui.painter()
        .rect_filled(response.rect, radius::CONTROL, fill);
}

/// Where the search is and how wide, between the controls at the left and the room that the
/// others may need.
fn search_place(bar: Rect, left: f32, right: f32) -> Rect {
    let center = bar.center().x;
    let room = 2.0 * (center - left - APART).min(right - RUN_ROOM - APART - center);
    let width = SEARCH.into_iter().find(|width| *width <= room);
    let width = width.unwrap_or(SEARCH[2]);
    let start = (center - width / 2.0).max(left + APART);
    control_at(start.round(), width, bar)
}

impl App {
    pub(crate) fn titlebar(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        let muted = ctx.input(|input| input.viewport().focused == Some(false));
        let fill = if muted { pal().side } else { pal().chrome };
        let action = egui::Panel::top("title")
            .exact_size(chrome::TITLE_BAR_HEIGHT)
            .frame(Frame::new().fill(fill))
            .show(root, |ui| {
                let bar = ui.max_rect();
                // Below the controls, which come later.
                drag_area(ui, ctx, bar);
                self.bar_controls(ui, ctx, bar, muted)
            })
            .inner;
        if let Some(action) = action {
            self.title_action(action, ctx);
        }
        if self.execution.runs.going().next().is_some() {
            // The time goes on.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    fn bar_controls(&self, ui: &mut Ui, ctx: &Context, bar: Rect, muted: bool) -> Option<Action> {
        let left = self.window_start(ui, ctx, bar);
        let (left, project) = self.project_button(ui, left, bar, muted);
        let (left, branch) = self.branch_button(ui, left, bar, muted);
        let right = bar.right()
            - if chrome::custom_frame() {
                chrome::CONTROLS_WIDTH
            } else {
                EDGE
            };
        let full = agent_width(ui);
        let place = search_place(bar, left, right - full - control::GAP);
        let search = search_box(ui, place).then_some(Action::Search);

        let state = self.agent_state();
        let narrow = right - bar.left() < NARROW;
        let width = match state {
            AgentState::Waiting => full,
            _ if narrow => HEIGHT,
            _ => full,
        };
        let agent = control_at(right - width, width, bar);
        let end = agent.left() - control::GAP;
        let run = self.run_control(ui, (place.right() + APART, end), bar, muted);
        let agent = self
            .agent_button(ui, agent, state, narrow, muted)
            .then_some(Action::Agent);
        window_end(ui, ctx, bar);
        project.or(branch).or(search).or(run).or(agent)
    }

    /// The buttons of the window on macOS, elsewhere the logo. Returns where the rest begins.
    fn window_start(&self, ui: &mut Ui, ctx: &Context, bar: Rect) -> f32 {
        if cfg!(target_os = "macos") {
            let place = Rect::from_min_max(pos2(bar.left() + 15.0, bar.top()), bar.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    chrome::window_buttons(ui, ctx);
                });
            });
            return bar.left() + 84.0;
        }
        if let Some(logo) = &self.logo {
            let center = pos2(bar.left() + 24.0, bar.center().y);
            let place = Rect::from_center_size(center, vec2(20.0, 20.0));
            egui::Image::new((logo.id(), place.size())).paint_at(ui, place);
        }
        bar.left() + 46.0
    }

    fn run_control(
        &self,
        ui: &mut Ui,
        (from, to): (f32, f32),
        bar: Rect,
        muted: bool,
    ) -> Option<Action> {
        let chosen = self.chosen_run();
        let nothing = self
            .workspace
            .as_ref()
            .is_none_or(|workspace| workspace.runs.is_empty());
        let script = self.active.and_then(|index| self.tabs.get(index));
        let script = script.is_some_and(|tab| crate::runs::script(&tab.relative).is_some());
        if nothing && !script && chosen.others == 0 {
            return add_configuration(ui, to, bar, to - from).then_some(Action::EditRuns);
        }
        let control = run::Control::new(ui, &chosen, muted, to - from);
        let width = control.width();
        let rect = control_at(to - width, width, bar);
        control.show(ui, rect, bar, |ui| self.run_menu(ui))
    }

    fn agent_state(&self) -> AgentState {
        let asks = |turn: &crate::AgentTurn| !turn.asks.is_empty();
        let changed = self.work.as_ref().map_or(0, |work| work.changes.len());
        if self.permission.is_some()
            || self.agent_turns.last().is_some_and(asks)
            || self.tasks.tasks.iter().any(|task| task.ask.is_some())
        {
            AgentState::Waiting
        } else if self.agent_job.is_some() {
            AgentState::Working
        } else if changed > 0 {
            AgentState::Changed(changed)
        } else {
            AgentState::Idle
        }
    }

    /// The agent button; true when pressed.
    fn agent_button(
        &self,
        ui: &Ui,
        rect: Rect,
        state: AgentState,
        narrow: bool,
        muted: bool,
    ) -> bool {
        let p = pal();
        let response = press(ui, rect, "title-agent", &t!("titlebar.agent.button"));
        let says = match state {
            AgentState::Idle => t!("titlebar.agent.open").into_owned(),
            AgentState::Working => t!("titlebar.agent.working").into_owned(),
            AgentState::Waiting => t!("titlebar.agent.waiting").into_owned(),
            AgentState::Changed(count) => crate::i18n::plural("titlebar.agent.changed", count),
        };
        parts::describe(ui, &response, &says);
        if state == AgentState::Waiting {
            let fill = p.chrome.lerp_to_gamma(p.amber, 0.14);
            let line = Stroke::new(1.0_f32, p.amber);
            ui.painter()
                .rect(rect, radius::CONTROL, fill, line, StrokeKind::Inside);
        }
        let shown = self.panels.shows(crate::tool_windows::Panel::Agent);
        quiet(ui, &response, shown);
        let mut parts = vec![match state {
            AgentState::Idle => Part::Icon(MenuIcon::Agent, if muted { p.muted } else { p.accent }),
            AgentState::Working => Part::Ring(None, p.accent),
            AgentState::Waiting => Part::Dot(p.amber, 8.0),
            AgentState::Changed(count) => Part::badge(ui, &count.to_string(), p.accent, p.base),
        }];
        let ink = match (shown, muted) {
            (true, _) => p.active_ink,
            (false, true) => p.muted,
            (false, false) => p.ink,
        };
        if state == AgentState::Waiting {
            let format = text::weighted(text::BODY, text::SEMIBOLD, p.ink);
            let label = t!("titlebar.agent.consent");
            parts.push(Part::Text(parts::text(ui, &label, format, f32::INFINITY)));
        } else if !narrow {
            let label = t!("titlebar.agent.name");
            parts.push(Part::Text(parts::name(ui, &label, ink, f32::INFINITY)));
        }
        let strip = Strip { parts, gap: 6.0 };
        let left = rect.center().x - strip.width() / 2.0;
        strip.paint(ui, left, rect.center().y);
        parts::inner_ring(ui, &response, radius::CONTROL);
        response.on_hover_text(says).clicked()
    }

    fn title_action(&mut self, action: Action, ctx: &Context) {
        match action {
            Action::PickProject => self.pick_project(ctx),
            Action::OpenProject(path) => self.open_project(&path, ctx),
            Action::CloseProject => self.close_project(),
            Action::Shelves => self.open_shelves(),
            Action::Push => self.push_from_title(),
            Action::Pull => self.pull_from_title(ctx),
            Action::ShowChanges => self.show_git_changes(),
            Action::ShowGit => {
                self.panels.show(crate::Sidebar::Git);
                self.git.wanted = true;
            }
            Action::Checkout(name, kind) => self.checkout_from_title(name, kind, ctx),
            Action::NewBranch => self.new_branch_from_title(),
            Action::PullStrategy(strategy) => {
                self.preferences.git_pull = strategy;
                self.save_preferences();
            }
            Action::Search => {
                self.palette.open = true;
                self.palette.focus = true;
            }
            Action::Agent if self.question_waits() => self.show_question(ctx, false),
            Action::Agent => {
                self.panels.toggle(crate::tool_windows::Panel::Agent);
            }
            action => self.run_action(&action, ctx),
        }
    }

    fn run_action(&mut self, action: &Action, ctx: &Context) {
        match *action {
            Action::Run(target) => self.launch_config(target, ctx),
            Action::RunChosen => self.run_task(ctx),
            Action::RunAndFix => self.fix_current_run(ctx),
            Action::Stop => {
                for id in self.chosen_runs() {
                    self.execution.runs.stop_for_good(id);
                }
            }
            Action::StopRun(id) => self.execution.runs.stop_for_good(id),
            Action::Fix(id) => self.fix_run(id, ctx),
            Action::StopFixing => self.stop_fixing(),
            Action::ShowRun(id) => {
                self.execution.runs.show(id);
                self.panels.show(Dock::Process(Stream::Output));
            }
            Action::Select(index) => self.choose_run(index),
            Action::EditRuns => self.open_run_editor(),
            Action::ShowPanel(dock) => self.show_panel(dock.into()),
            Action::Detect => {
                self.detect_soon();
                ctx.request_repaint();
            }
            _ => {}
        }
    }

    /// The runs of the chosen configuration.
    fn chosen_runs(&self) -> Vec<RunId> {
        let Some(workspace) = &self.workspace else {
            return Vec::new();
        };
        let config = workspace.runs.get(self.task);
        config.map_or_default(|config| {
            let key = crate::execution::Key::Config(crate::runs::Chosen::of(config));
            self.execution.runs.going_of(&key, &workspace.runs)
        })
    }
}

/// The room for the widest word of the agent button.
fn agent_width(ui: &Ui) -> f32 {
    let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
    let widest = [t!("titlebar.agent.name"), t!("titlebar.agent.consent")]
        .into_iter()
        .map(|label| {
            let label = parts::text(ui, &label, format.clone(), f32::INFINITY);
            label.size().x
        })
        .fold(0.0, f32::max);
    AGENT.max(widest + control::ICON + 6.0 + 16.0)
}

/// The buttons of the window where the system does not draw them.
fn window_end(ui: &mut Ui, ctx: &Context, bar: Rect) {
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let place = bar.shrink(chrome::TITLE_BAR_MARGIN);
    let builder = egui::UiBuilder::new().max_rect(place).layout(layout);
    ui.scope_builder(builder, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        chrome::windows_controls(ui, ctx);
    });
}

/// What stands in the place of the run control while there is nothing to run; true when pressed.
fn add_configuration(ui: &Ui, right: f32, bar: Rect, room: f32) -> bool {
    let p = pal();
    let label = t!("titlebar.run.add");
    let strip = Strip {
        parts: vec![
            Part::Icon(MenuIcon::Plus, p.muted),
            Part::Text(parts::name(ui, &label, p.muted, room - 42.0)),
        ],
        gap: 6.0,
    };
    let width = 8.0 + strip.width() + 12.0;
    let rect = control_at(right - width, width, bar);
    let response = press(ui, rect, "run-add", &label);
    quiet(ui, &response, false);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(radius::CONTROL),
        Stroke::new(1.0_f32, p.line),
        egui::StrokeKind::Inside,
    );
    strip.paint(ui, rect.left() + 8.0, rect.center().y);
    parts::inner_ring(ui, &response, radius::CONTROL);
    response.clicked()
}

/// A folder in at most `limit` characters: `~` stands for the home folder, and a long path
/// keeps its end, which tells projects apart.
fn short_location(folder: &Path, home: Option<&Path>, limit: usize) -> String {
    let location = match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => crate::welcome::display_path(&Path::new("~").join(rest)),
        None => crate::welcome::display_path(folder),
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

/// Moves the window, and maximizes it on a double click.
fn drag_area(ui: &Ui, ctx: &Context, rect: Rect) {
    let drag = ui.interact(rect, ui.scope_id().with("drag"), Sense::click_and_drag());
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
}

/// The field that opens the search in its place; true when clicked.
fn search_box(ui: &Ui, rect: Rect) -> bool {
    let p = pal();
    let response = press(ui, rect, "title-search", &t!("titlebar.search"));
    let hovered = response.hovered();
    ui.painter().rect(
        rect,
        radius::CONTROL,
        if hovered { p.side } else { p.base },
        Stroke::new(1.0_f32, if hovered { p.accent_line } else { p.line }),
        egui::StrokeKind::Inside,
    );
    let y = rect.center().y;
    let icon = Part::Icon(MenuIcon::Search, p.muted);
    let shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
    let shortcut = menu_list::keys(ui, shortcut);
    if rect.width() > SEARCH[2] {
        icon.paint(ui, rect.left() + 10.0, y);
        let hint = if rect.width() >= SEARCH[0] {
            t!("sidebar.palette.hint")
        } else {
            t!("titlebar.search.short")
        };
        let key = menu_list::key_width(ui, &shortcut);
        let format = egui::TextFormat::simple(egui::FontId::proportional(text::BODY), p.muted);
        let hint = parts::text(ui, &hint, format, rect.width() - 34.0 - key - 13.0);
        parts::paint_text(ui, &hint, rect.left() + 34.0, y);
        menu_list::paint_key(ui, &shortcut, rect.right() - 5.0, y);
    } else {
        icon.paint(ui, rect.center().x - control::ICON / 2.0, y);
    }
    parts::inner_ring(ui, &response, radius::CONTROL);
    let hint = format!("{} ({shortcut})", t!("titlebar.search"));
    response.on_hover_text(hint).clicked()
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
        app.title_action(Action::Run(RunTarget::ActiveFile), &ctx);
        assert!(app.execution.runs.tabs().is_empty());
        Ok(())
    }

    #[test]
    fn the_search_depends_on_the_window_and_not_on_what_runs() {
        let bar = |width| Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 44.0));
        // At 1280 it is whole and in the middle, and the smallest window has only the icon.
        let place = search_place(bar(1280.0), 300.0, 1050.0);
        assert!((place.width() - SEARCH[0]).abs() < 0.1);
        assert!((place.center().x - 640.0).abs() < 1.0);
        let place = search_place(bar(900.0), 300.0, 670.0);
        assert!((place.width() - SEARCH[2]).abs() < 0.1);
        // Long names at the left push it away in place of being covered.
        assert!(search_place(bar(900.0), 460.0, 670.0).left() >= 460.0);
    }

    #[test]
    fn run_picker_opens_without_an_environment_picker() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.environment = "Staging".into();
        if let Some(workspace) = &mut app.workspace {
            workspace.runs = vec![crate::RunConfig {
                name: "Suite".into(),
                program: "true".into(),
                ..Default::default()
            }];
        }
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
        let pos = label(&idle, "Suite").expect("run picker");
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

    #[test]
    fn the_rows_of_an_open_run_menu_stay_when_a_run_ends() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.language_servers = false;
        app.open_project(project.path(), &ctx);
        let (program, args) = if cfg!(windows) {
            ("cmd.exe", "/C ping -n 60 127.0.0.1")
        } else {
            ("sleep", "60")
        };
        let config = |name: &str| crate::RunConfig {
            name: name.into(),
            program: program.into(),
            args: args.into(),
            directory: ".".into(),
            ..Default::default()
        };
        if let Some(workspace) = &mut app.workspace {
            workspace.settings.run_configurations = vec![config("Server"), config("Suite")];
        }
        app.recompose_runs();
        app.launch_config(RunTarget::Configured(0), &ctx);
        let id = app.execution.runs.tabs()[0].id;
        let frame = |app: &mut App, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            ctx.run_ui_quiet(input, |ui| app.titlebar(ui))
        };
        // Only the menu names the second configuration.
        let suite = |output: &egui::FullOutput| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Suite" => Some(text.pos),
                _ => None,
            })
        };
        let press = |app: &mut App, pos| {
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let _ = frame(app, vec![egui::Event::PointerMoved(pos), button]);
            }
            let _ = frame(app, Vec::new());
            frame(app, Vec::new())
        };
        let idle = frame(&mut app, Vec::new());
        let control = idle.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Server" => {
                Some(text.pos + vec2(4.0, 4.0))
            }
            _ => None,
        });
        let control = control.expect("the run control");
        let before = suite(&press(&mut app, control)).expect("the open menu");

        app.execution.runs.stop_for_good(id);
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.execution.runs.going().next().is_some() {
            assert!(std::time::Instant::now() < limit);
            app.poll(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
            let shown = frame(&mut app, Vec::new());
            assert_eq!(suite(&shown), Some(before));
        }
        let shown = frame(&mut app, Vec::new());
        assert_eq!(suite(&shown), Some(before));
        // Opened again, it has no more what ended.
        let closed = press(&mut app, control);
        assert_eq!(suite(&closed), None);
        let again = suite(&press(&mut app, control)).expect("the open menu");
        assert!(again.y < before.y, "{again:?} {before:?}");
        Ok(())
    }
}
