use crate::button::{ActionButton, IconButton};
use crate::empty_state::EmptyState;
use crate::list_row::ListRow;
use crate::menu;
use crate::panel_header::PanelHeader;
use crate::segmented::{Choice, Segmented};
use crate::toolbar::{Action, Toolbar};
use crate::ui::menu_icons::MenuIcon;
use std::borrow::Cow;

use super::problem_rows;
use crate::output_links::{Link, Links};
use crate::tabs;
use crate::theme;
use crate::tool_windows::{Edge, Panel, tabs_of};
use crate::{
    App, CCursor, CCursorRange, Context, Dock, Frame, Key, Location, Path, RichText, Stream, Ui,
    chrome, fixes, language, make, pal, testing, workspace,
};

/// Lets a panel at the bottom cover the window, or takes it back.
fn maximize_button(maximized: bool) -> IconButton {
    if maximized {
        IconButton::new(MenuIcon::Restore, t!("chrome.panel.restore"))
    } else {
        IconButton::new(MenuIcon::Maximize, t!("chrome.panel.maximize"))
    }
}

/// What the bar of the shell does.
#[derive(Clone, Copy)]
enum Shell {
    Copy,
    Fix,
    New,
}

impl App {
    /// A result panel: its title and what it shows.
    pub(super) fn dock_panel(&mut self, ui: &mut Ui, ctx: &Context, dock: Dock) {
        if self.make.is_none() {
            self.make = self
                .workspace
                .as_ref()
                .map(|workspace| make::targets(workspace.root()));
        }
        let selected = self.dock_header(ui, ctx, dock);
        // The response draws its own rows and rules, edge to edge.
        let margin = if matches!(
            dock,
            Dock::Http | Dock::Problems | Dock::History | Dock::Branches | Dock::Tests
        ) || dock == Dock::Process(Stream::Output)
        {
            egui::Margin::ZERO
        } else {
            egui::Margin::symmetric(12, 6)
        };
        let click = Frame::new()
            .inner_margin(margin)
            .show(ui, |ui| match selected {
                Some(selected) => tabs::panel(ui, selected, |ui| self.dock_body(ui, ctx, dock)),
                None => self.dock_body(ui, ctx, dock),
            })
            .inner;
        match click {
            Some(DockClick::Open(location)) => self.navigate(&location),
            Some(DockClick::Link(link)) => {
                let tab = self.execution.runs.shown_mut();
                let links = tab.and_then(|tab| tab.console.linked().1);
                let there = links.is_some_and(|links| links.leads(&link));
                self.open_link(&link, there);
            }
            Some(DockClick::Fix(line)) => {
                self.fix_error(&fixes::Source::Problems(vec![line]), "", ctx);
            }
            Some(DockClick::Module(fix)) => (fix.run)(self, &fix.argument),
            Some(DockClick::FixAll) => self.fix_problems(ctx),
            Some(DockClick::Make(MakeAction::Run(target))) => self.run_make(&target, ctx),
            Some(DockClick::Make(MakeAction::Open(line))) => {
                self.open_at(
                    Path::new("Makefile"),
                    language::Position { line, character: 0 },
                );
            }
            None => {}
        }
    }

    /// Opens the file of a link at its line, if it is still there.
    pub(super) fn open_link(&mut self, link: &Link, there: bool) {
        if !there {
            self.status = t!("dock.output.gone", file = link.file).into_owned();
            return;
        }
        let position = language::Position {
            line: link.line.saturating_sub(1),
            character: link.column.saturating_sub(1),
        };
        // A panel over the whole window would hide the file.
        self.panels.maximized = false;
        self.open_at(Path::new(&link.file), position);
    }

    /// The title of a result panel, then its menu, maximize and hide on the right. Panels that share
    /// a place have their tabs instead of the title; this gives the selected one.
    fn dock_header(&mut self, ui: &mut Ui, ctx: &Context, dock: Dock) -> Option<egui::Id> {
        let panel = Panel::Dock(dock);
        if tabs_of(panel).is_empty() {
            PanelHeader::new(&dock_title(dock)).show(ui, |ui| self.dock_buttons(ui, panel));
            return None;
        }
        let mut selected = None;
        let header = Frame::new().fill(pal().panel).show(ui, |ui| {
            let size = egui::vec2(ui.available_width(), theme::tab::HEIGHT);
            ui.allocate_ui_with_layout(
                size,
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.add_space(5.0);
                    self.dock_buttons(ui, panel);
                    selected = Some(self.dock_tabs(ui, ctx, dock));
                },
            );
        });
        chrome::bottom_border(ui, header.response.rect, pal().line);
        selected
    }

    /// From the right: hide, the menu, and at the bottom maximize.
    fn dock_buttons(&mut self, ui: &mut Ui, panel: Panel) {
        self.panel_buttons(ui, panel, &t!("dock.hide_tooltip"));
        if self.panels.setup(panel).slot.edge() == Edge::Bottom
            && ui.add(maximize_button(self.panels.maximized)).clicked()
        {
            self.panels.maximized = !self.panels.maximized;
        }
        if panel == Dock::Search.into() {
            self.unpin_button(ui);
        }
    }

    /// Takes the search back to its window.
    fn unpin_button(&mut self, ui: &mut Ui) {
        let button = IconButton::new(MenuIcon::Pin, t!("search.unpin")).selected(true);
        if ui.add(button).clicked() {
            self.pin_search(false);
        }
    }

    /// The content of a result panel; a location or Make target the user clicked.
    fn dock_body(&mut self, ui: &mut Ui, ctx: &Context, dock: Dock) -> Option<DockClick> {
        match dock {
            Dock::Process(Stream::Terminal) => {
                self.terminal_modes(ui);
                if self.shell.interactive {
                    self.shell_view(ui, ctx);
                    return None;
                }
                self.failed_command_bar(ui, ctx);
                self.terminal_input(ui, ctx);
            }
            Dock::Process(Stream::Output) => {
                return self.output_view(ui, ctx);
            }
            Dock::History => {
                self.history_view(ui, ctx);
                return None;
            }
            Dock::Branches => {
                self.branches_view(ui, ctx);
                return None;
            }
            Dock::Sql => {
                // The result grid scrolls by itself and lays out only the rows in view.
                self.sql_view(ui);
                return None;
            }
            Dock::Tests => {
                self.tests_view(ui, ctx);
                return None;
            }
            Dock::Search => {
                self.search_view(ui, ctx);
                return None;
            }
            Dock::Debug => {
                self.debug_view(ui, ctx);
                return None;
            }
            Dock::Http => {
                self.http_response(ui);
                return None;
            }
            _ => {}
        }
        if matches!(dock, Dock::Process(_) | Dock::Elasticsearch) {
            return self.dock_text(ui, dock, true);
        }
        let mut click = None;
        egui::ScrollArea::vertical()
            .id_salt("dock-content")
            .auto_shrink([false, true])
            .show(ui, |ui| click = self.dock_content(ui, dock));
        click
    }

    /// The tabs of the runs, and what the shown one has: its results, or what it wrote.
    fn output_view(&mut self, ui: &mut Ui, ctx: &Context) -> Option<DockClick> {
        let page = self.run_results(ui, ctx);
        if page == Some(testing::Page::Tests) {
            return None;
        }
        Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                match self.no_results() {
                    Some(text) => self.no_results_bar(ui, &text, ctx),
                    None => self.fix_bar(ui, ctx),
                }
                // The bar of a run with tests has the button that copies.
                self.dock_text(ui, Dock::Process(Stream::Output), page.is_none())
            })
            .inner
    }

    /// The text of a program or an answer. It scrolls both ways, and the button that copies it
    /// stays in place.
    fn dock_text(&mut self, ui: &mut Ui, dock: Dock, copies: bool) -> Option<DockClick> {
        let run = self.execution.runs.shown();
        let run = run.filter(|_| dock == Dock::Process(Stream::Output));
        let id = ("dock-content", run.map(|tab| tab.id));
        let text = match dock {
            Dock::Process(Stream::Terminal) => self.execution.terminal.log(),
            Dock::Process(Stream::Output) => {
                let shown = self.execution.runs.shown();
                shown.map_or("", |tab| tab.console.log())
            }
            _ => &self.elastic.result,
        };
        let copies = copies && (!text.is_empty() || dock == Dock::Elasticsearch);
        if copies
            && ui
                .add(ActionButton::secondary(t!("common.copy")).toolbar())
                .clicked()
        {
            ui.ctx().copy_text(text.to_owned());
        }
        let mut click = None;
        egui::ScrollArea::both()
            .id_salt(id)
            .auto_shrink([false, false])
            .stick_to_bottom(dock != Dock::Elasticsearch)
            .show(ui, |ui| click = self.dock_content(ui, dock));
        click
    }

    /// Interactive shell or single commands, with the shell's copy and restart buttons.
    fn terminal_modes(&mut self, ui: &mut Ui) {
        let mut fix = None;
        ui.horizontal(|ui| {
            let options = [
                Choice::new(true, t!("dock.terminal.shell"))
                    .hint(t!("dock.terminal.shell_tooltip")),
                Choice::new(false, t!("dock.terminal.commands"))
                    .hint(t!("dock.terminal.commands_tooltip")),
            ];
            let modes = Segmented::new(t!("dock.terminal.mode"), options);
            if modes.show(ui, &mut self.shell.interactive) {
                self.shell.focus = self.shell.interactive;
            }
            if !self.shell.interactive {
                return;
            }
            let Some(shell) = &self.shell.terminal else {
                return;
            };
            let copy = Action::new(
                Shell::Copy,
                t!("dock.terminal.copy_screen"),
                t!("dock.terminal.copy_screen_tooltip"),
            );
            let ask = Action::new(
                Shell::Fix,
                t!("dock.fix_with_agent"),
                t!("dock.terminal.fix_tooltip"),
            );
            let new = Action::new(Shell::New, t!("dock.terminal.new_shell"), "");
            let bar = Toolbar::new(t!("dock.terminal.actions"))
                .action(copy.icon(MenuIcon::Copy))
                .action(ask.icon(MenuIcon::Agent).enabled(self.agent_job.is_none()))
                .action(new.icon(MenuIcon::Plus));
            let room = ui.available_width();
            match bar.show(ui, room) {
                Some(Shell::Copy) => ui.ctx().copy_text(shell.contents()),
                Some(Shell::Fix) => fix = Some(shell.contents()),
                Some(Shell::New) => {
                    self.shell.terminal = None;
                    self.shell.error = None;
                    self.shell.focus = true;
                }
                None => {}
            }
        });
        if let Some(screen) = fix {
            let ctx = ui.ctx().clone();
            self.fix_error(&fixes::Source::Shell, &screen, &ctx);
        }
    }

    fn dock_content(&mut self, ui: &mut Ui, dock: Dock) -> Option<DockClick> {
        match dock {
            Dock::Process(Stream::Terminal) => {
                let terminal = &self.execution.terminal;
                if !terminal.log().is_empty() {
                    text_rows(ui, "dock-terminal", terminal.log(), None, |_| None);
                }
                if terminal.is_active() {
                    ui.spinner();
                }
                None
            }
            Dock::Process(Stream::Output) => {
                let Some(tab) = self.execution.runs.shown_mut() else {
                    EmptyState::new(MenuIcon::Play, t!("dock.output.none"))
                        .about(t!("dock.output.empty"))
                        .show(ui);
                    return None;
                };
                let (id, tests) = (tab.id, tab.tests.is_some());
                let (log, links) = tab.console.linked();
                if log.is_empty() {
                    return None;
                }
                // Outputs of the same length and with the same ends are not the same.
                let tint = if tests { test_line } else { |_: &str| None };
                let link = ui.push_id(id, |ui| text_rows(ui, ("dock-log", id), log, links, tint));
                link.inner.map(DockClick::Link)
            }
            Dock::Usages => {
                if self.usages.is_empty() {
                    EmptyState::new(MenuIcon::Search, t!("dock.usages.none"))
                        .about(t!("dock.usages.empty"))
                        .show(ui);
                    return None;
                }
                let mut open = None;
                for location in &self.usages {
                    if self.location_row(ui, location, "").clicked() {
                        open = Some(DockClick::Open(location.clone()));
                    }
                }
                open
            }
            Dock::Elasticsearch => {
                text_rows(ui, "dock-elastic", &self.elastic.result, None, |_| None);
                None
            }
            Dock::Problems => self.problem_list(ui),
            Dock::Make => self.make_targets(ui).map(DockClick::Make),
            _ => None,
        }
    }

    fn problem_list(&self, ui: &mut Ui) -> Option<DockClick> {
        let entries: Vec<_> = self.diagnostic_entries().collect();
        if entries.is_empty() {
            EmptyState::new(MenuIcon::CircleCheck, t!("dock.problems.none"))
                .about(t!("dock.problems.empty"))
                .show(ui);
            return None;
        }
        let (errors, warnings) = self.problem_counts();
        ui.add_space(9.0);
        let mut open = None;
        let fix_all = problem_rows::summary(
            ui,
            entries.len(),
            warnings,
            errors,
            self.diagnostics.reported.contexts(),
            (errors > 0).then(|| (t!("dock.problems.fix"), self.agent_job.is_none())),
        );
        if fix_all {
            open = Some(DockClick::FixAll);
        }
        for (uri, diagnostic) in entries {
            let Some(range) = diagnostic.range() else {
                continue;
            };
            let location = Location {
                uri: uri.clone(),
                range,
            };
            let source = diagnostic.value["source"].as_str().unwrap_or_default();
            let message = diagnostic.value["message"].as_str().unwrap_or_default();
            let reported = self.diagnostics.reported.find(uri, source, message);
            let title = if reported.is_some() {
                message.to_owned()
            } else {
                diagnostic.label()
            };
            let detail = reported
                .and_then(|problem| problem.detail.clone())
                .unwrap_or_else(|| self.place(&location));
            let fixes = reported.map_or(&[][..], |problem| problem.fixes.as_slice());
            let labels: Vec<&str> = fixes.iter().map(|fix| fix.label.as_str()).collect();
            let severity = diagnostic.value["severity"].as_u64().unwrap_or(1);
            let clicked = problem_rows::row(ui, severity, &title, &detail, &labels);
            if let Some(fix) = clicked.fix.and_then(|at| fixes.get(at)) {
                open = Some(DockClick::Module(fix.clone()));
            } else if clicked.title.clicked() {
                open = Some(DockClick::Open(location));
            }
            menu::context(&clicked.title).show(|ui| {
                if menu::item(ui, t!("dock.fix_with_agent")).clicked() {
                    if let Some(workspace) = &self.workspace {
                        open = Some(DockClick::Fix(fixes::problem_line(
                            workspace.root(),
                            uri,
                            diagnostic.value,
                        )));
                    }
                    ui.close();
                }
            });
        }
        open
    }

    /// Where a location is: `src/main.rs:3, 17`, with the line and the column from one.
    fn place(&self, location: &Location) -> String {
        let Ok(path) = location.uri.to_file_path() else {
            return String::new();
        };
        let display = self
            .workspace
            .as_ref()
            .and_then(|workspace| path.strip_prefix(workspace.root()).ok())
            .unwrap_or(&path);
        format!(
            "{}:{}, {}",
            display.display(),
            location.range.start.line + 1,
            location.range.start.character + 1
        )
    }

    /// Makefile targets with a run button and a link to their line.
    fn make_targets(&self, ui: &mut Ui) -> Option<MakeAction> {
        let mut action = None;
        for target in self.make.iter().flatten() {
            ui.horizontal(|ui| {
                let run = IconButton::run(format!("make {}", target.name)).row();
                if ui.add(run).clicked() {
                    action = Some(MakeAction::Run(target.name.clone()));
                }
                ui.label(RichText::new(&target.name).monospace().color(pal().ink));
                if !target.description.is_empty() {
                    ui.label(RichText::new(&target.description).color(pal().muted));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let link =
                        crate::link::Link::new(format!("Makefile:{}", target.line + 1)).code();
                    if ui.add(link).clicked() {
                        action = Some(MakeAction::Open(target.line));
                    }
                });
            });
        }
        action
    }

    fn terminal_input(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let mut remember = false;
        egui::Panel::bottom("command-line")
            .show_separator_line(false)
            .frame(Frame::new())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("›").monospace().color(pal().accent));
                    let busy = self.execution.terminal.is_active();
                    let id = egui::Id::unique("terminal-input");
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
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "the line of a terminal has no frame"
                    )]
                    let edit = egui::TextEdit::singleline(&mut self.command_line)
                        .id(id)
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(3, 0)))
                        .font(egui::TextStyle::Monospace)
                        .hint_text(t!("dock.terminal.input_hint"))
                        .desired_width((ui.available_width() - 90.0).max(24.0));
                    let input = ui.add_enabled(!busy, edit);
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    if busy {
                        if ui
                            .add(ActionButton::secondary(t!("common.stop")).row())
                            .clicked()
                        {
                            self.execution.terminal.stop();
                        }
                    } else {
                        let clean = self.command_line.trim().is_empty();
                        if !clean
                            && (ui
                                .add(ActionButton::secondary(t!("dock.terminal.run")).row())
                                .clicked()
                                || enter)
                        {
                            let line = std::mem::take(&mut self.command_line);
                            self.command_history.push(&line);
                            remember = true;
                            self.execution.terminal.start(
                                workspace::terminal(
                                    workspace.root(),
                                    &line,
                                    &workspace.settings.variables(&self.environment),
                                    ctx,
                                ),
                                &line,
                            );
                            input.request_focus();
                        } else if clean
                            && ui
                                .add(ActionButton::secondary(t!("dock.terminal.clear")).row())
                                .clicked()
                        {
                            self.execution.terminal.clear();
                        }
                    }
                });
            });
        if remember {
            self.persist_session();
        }
    }

    fn location_row(&self, ui: &mut Ui, location: &Location, detail: &str) -> egui::Response {
        let Ok(path) = location.uri.to_file_path() else {
            return ui.label(detail);
        };
        let display = self
            .workspace
            .as_ref()
            .and_then(|workspace| path.strip_prefix(workspace.root()).ok())
            .unwrap_or(&path);
        let text = format!(
            "{}:{}:{}  {detail}",
            display.display(),
            location.range.start.line + 1,
            location.range.start.character + 1
        );
        let font = egui::FontId::proportional(theme::text::BODY);
        ListRow::new().line(ui, &text, font, theme::row::PADDING)
    }
}

enum MakeAction {
    Run(String),
    Open(usize),
}

/// What a click in the dock asks for, handled once the panel is drawn.
enum DockClick {
    Open(Location),
    /// Open a file that the output of a run names.
    Link(Link),
    /// Hand one problem, as `path:line: message`, to the agent.
    Fix(String),
    /// What a feature offers to do about its own problem.
    Module(crate::problems::Fix),
    /// Hand every error to the agent.
    FixAll,
    Make(MakeAction),
}

/// The title of a result panel.
pub(super) fn dock_title(dock: Dock) -> Cow<'static, str> {
    match dock {
        Dock::Process(Stream::Terminal) => t!("rail.terminal"),
        Dock::Problems => t!("dock.tab.problems"),
        Dock::Tests => t!("dock.tab.tests"),
        Dock::Debug => t!("dock.tab.debug"),
        Dock::History => t!("dock.tab.history"),
        Dock::Branches => t!("dock.tab.branches"),
        Dock::Process(Stream::Output) => t!("dock.tab.output"),
        Dock::Make => Cow::Borrowed("Make"),
        Dock::Elasticsearch => Cow::Borrowed("Elasticsearch"),
        Dock::Http => Cow::Borrowed("HTTP"),
        Dock::Sql => Cow::Borrowed("SQL"),
        Dock::Search => t!("rail.search"),
        Dock::Usages => t!("dock.tab.usages"),
    }
}

/// Line starts of a text, remembered while the text stays the same.
#[derive(Clone)]
struct LineIndex {
    key: (usize, u64),
    /// The widest line that was drawn. The rows in view alone would move the horizontal bar.
    width: f32,
    starts: std::sync::Arc<[usize]>,
}

/// Cheap identity of a text: its length and a hash of both ends, so a changed text is
/// noticed without hashing all of it every frame.
fn text_key(text: &str) -> (usize, u64) {
    use std::hash::{Hash, Hasher};
    let bytes = text.as_bytes();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes[..bytes.len().min(64)].hash(&mut hasher);
    bytes[bytes.len().saturating_sub(64)..].hash(&mut hasher);
    (bytes.len(), hasher.finish())
}

/// Long output as one monospace label per line, drawing only the lines in view. Lines are split
/// once per change of the text. Returns the link that was clicked.
pub(super) fn text_rows(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    text: &str,
    mut links: Option<&mut Links>,
    tint: impl Fn(&str) -> Option<egui::Color32>,
) -> Option<Link> {
    let key = text_key(text);
    let slot = egui::Id::unique(id);
    let cached = ui.data(|data| data.get_temp::<LineIndex>(slot));
    let width = cached.as_ref().map_or(0.0, |index| index.width);
    let starts = match cached {
        Some(index) if index.key == key => index.starts,
        _ => {
            let mut starts = vec![0];
            starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
            if text.ends_with('\n') {
                starts.pop();
            }
            let starts: std::sync::Arc<[usize]> = starts.into();
            let index = LineIndex {
                key,
                width,
                starts: std::sync::Arc::clone(&starts),
            };
            ui.data_mut(|data| data.insert_temp(slot, index));
            starts
        }
    };
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
    let total = starts.len();
    let clip = ui.clip_rect();
    let top = ui.cursor().min.y;
    let first = crate::chrome::whole(((clip.min.y - top) / row_height).floor()).min(total);
    let last = (crate::chrome::whole(((clip.max.y - top) / row_height).ceil()) + 1).min(total);
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.set_min_width(width);
    ui.add_space(row_height * first as f32);
    let mut clicked = None;
    for line in first..last {
        let end = starts.get(line + 1).copied().unwrap_or(text.len());
        let row = text[starts[line]..end].trim_end_matches(['\n', '\r']);
        let row = if row.is_empty() { " " } else { row };
        let found = links.as_mut().and_then(|links| links.of(row));
        if let Some(found) = found.filter(|found| !found.is_empty()) {
            clicked = linked_row(ui, (line, row), &found).or(clicked);
            continue;
        }
        let mut shown = RichText::new(row).monospace();
        if let Some(color) = tint(row) {
            shown = shown.color(color);
        }
        ui.add(egui::Label::new(shown).wrap_mode(egui::TextWrapMode::Extend));
    }
    ui.add_space(row_height * total.saturating_sub(last) as f32);
    let drawn = ui.min_rect().width();
    if drawn > width {
        ui.data_mut(|data| {
            if let Some(mut index) = data.get_temp::<LineIndex>(slot) {
                index.width = drawn;
                data.insert_temp(slot, index);
            }
        });
    }
    clicked
}

/// The color of a line in the console of a run with tests: its command, and errors of a compiler.
fn test_line(line: &str) -> Option<egui::Color32> {
    if line.starts_with("› ") {
        Some(pal().muted)
    } else {
        (line.starts_with("error:") || line.starts_with("error[")).then(|| pal().error)
    }
}

/// A row with links. It stays one label, so that its text is selected and copied as in the other
/// rows, and the links lie over it.
pub(super) fn linked_row(ui: &mut Ui, (line, row): (usize, &str), links: &[Link]) -> Option<Link> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut add = |text: &str, color| {
        job.append(text, 0.0, egui::TextFormat::simple(font.clone(), color));
    };
    let mut end = 0;
    for link in links {
        add(&row[end..link.range.start], egui::Color32::PLACEHOLDER);
        add(&row[link.range.clone()], pal().accent);
        end = link.range.end;
    }
    add(&row[end..], egui::Color32::PLACEHOLDER);
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let shown = std::sync::Arc::clone(&galley);
    let label = ui.add(egui::Label::new(galley).wrap_mode(egui::TextWrapMode::Extend));
    let x = |at: usize| {
        let cursor = CCursor::new(row[..at].chars().count());
        label.rect.left() + shown.pos_from_cursor(cursor).left()
    };
    let mut clicked = None;
    for (index, link) in links.iter().enumerate() {
        let rect = egui::Rect::from_x_y_ranges(
            x(link.range.start)..=x(link.range.end),
            label.rect.y_range(),
        );
        // Only a click: a drag that starts here selects the text of the label below.
        let id = ui.scope_id().with(("link", line, index));
        let response = ui.interact(rect, id, egui::Sense::click());
        let name = t!("dock.output.open", file = link.file, line = link.line);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, ui.is_enabled(), &*name));
        if response.hovered() || response.has_focus() {
            let stroke = egui::Stroke::new(1.0_f32, pal().accent);
            ui.painter()
                .hline(rect.x_range(), rect.bottom() - 1.0, stroke);
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.on_hover_text(&*name).clicked() {
            clicked = Some(link.clone());
        }
    }
    clicked
}

#[cfg(test)]
mod tests;
