use std::borrow::Cow;

use super::problem_rows;
use crate::chrome::paint_icon;
use crate::{
    App, CCursor, CCursorRange, Context, Dock, Frame, Key, Location, Path, RichText, Stream, Ui,
    chrome, fixes, language, make, pal, workspace,
};

impl App {
    pub(super) fn result_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        if let Some(dock) = self.dock {
            self.last_dock = dock;
        }
        if self.make.is_none() {
            self.make = self
                .workspace
                .as_ref()
                .map(|workspace| make::targets(workspace.root()));
        }
        let panel = if self.dock_max {
            egui::Panel::bottom("dock-max")
                .exact_size(ui.available_height())
                .resizable(false)
        } else {
            egui::Panel::bottom("dock")
                .default_size(216.0)
                .min_size(100.0)
                .resizable(true)
        };
        let mut click = None;
        panel
            .frame(Frame::new().fill(pal().terminal))
            .show(ui, |ui| {
                // egui stores the panel height from its content, so short content would undo a resize.
                ui.set_min_height(ui.max_rect().height());
                self.dock_tabs(ui);
                // The response draws its own rows and rules, edge to edge.
                let margin = if matches!(
                    self.dock,
                    Some(Dock::Http | Dock::Problems | Dock::History | Dock::Branches)
                ) {
                    egui::Margin::ZERO
                } else {
                    egui::Margin::symmetric(12, 6)
                };
                Frame::new()
                    .inner_margin(margin)
                    .show(ui, |ui| click = self.dock_body(ui, ctx));
            });
        match click {
            Some(DockClick::Open(location)) => self.navigate(&location),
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

    /// The dock's tabs, then hide and maximize on the right.
    fn dock_tabs(&mut self, ui: &mut Ui) {
        let has_make = self
            .make
            .as_ref()
            .is_some_and(|targets| !targets.is_empty());
        let atlas = self.icon_atlas.clone();
        let atlas = atlas.as_ref();
        let header = Frame::new().fill(pal().panel).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let tab_width = (ui.available_width() - 69.0).max(0.0);
                ui.allocate_ui(egui::vec2(tab_width, 38.0), |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt("dock-tabs")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add_space(7.0);
                                for (dock, icon) in DOCK_TABS {
                                    if dock == Dock::Make && !has_make {
                                        continue;
                                    }
                                    let count = match dock {
                                        Dock::Problems => {
                                            let (errors, warnings) = self.problem_counts();
                                            Some(errors + warnings).filter(|total| *total > 0).map(
                                                |count| chrome::Badge {
                                                    count,
                                                    warning: true,
                                                },
                                            )
                                        }
                                        _ => None,
                                    };
                                    if chrome::tab_with_badge(
                                        ui,
                                        atlas,
                                        Some(icon),
                                        &dock_title(dock),
                                        self.dock == Some(dock),
                                        count,
                                        self.preferences.navigation_icons_only,
                                    )
                                    .clicked()
                                    {
                                        self.dock = Some(dock);
                                        self.git.wanted |=
                                            matches!(dock, Dock::History | Dock::Branches);
                                    }
                                }
                            });
                        });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(7.0);
                    if chrome::icon_button(ui, atlas, 11, &t!("dock.hide_tooltip"), false).clicked()
                    {
                        self.dock = None;
                    }
                    if chrome::maximize_button(ui, self.dock_max).clicked() {
                        self.dock_max = !self.dock_max;
                    }
                });
            });
        });
        chrome::bottom_border(ui, header.response.rect, pal().line);
    }

    /// The content of the selected dock tab; a location or Make target the user clicked.
    fn dock_body(&mut self, ui: &mut Ui, ctx: &Context) -> Option<DockClick> {
        match self.dock? {
            Dock::Process(Stream::Terminal) => {
                self.terminal_modes(ui);
                if self.shell.interactive {
                    self.shell_view(ui, ctx);
                    return None;
                }
                self.failed_command_bar(ui, ctx);
                self.terminal_input(ui, ctx);
            }
            Dock::Process(Stream::Output) => self.fix_bar(ui, ctx),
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
        let mut click = None;
        egui::ScrollArea::vertical()
            .id_salt("dock-content")
            .stick_to_bottom(matches!(self.dock, Some(Dock::Process(_))))
            .show(ui, |ui| click = self.dock_content(ui));
        click
    }

    /// Interactive shell or single commands, with the shell's copy and restart buttons.
    fn terminal_modes(&mut self, ui: &mut Ui) {
        let mut fix = None;
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.shell.interactive, t!("dock.terminal.shell"))
                .on_hover_text(t!("dock.terminal.shell_tooltip"))
                .clicked()
            {
                self.shell.interactive = true;
                self.shell.focus = true;
            }
            if ui
                .selectable_label(!self.shell.interactive, t!("dock.terminal.commands"))
                .on_hover_text(t!("dock.terminal.commands_tooltip"))
                .clicked()
            {
                self.shell.interactive = false;
            }
            if !self.shell.interactive {
                return;
            }
            if let Some(shell) = &self.shell.terminal {
                if ui
                    .add(crate::theme::compact(t!("dock.terminal.copy_screen")))
                    .on_hover_text(t!("dock.terminal.copy_screen_tooltip"))
                    .clicked()
                {
                    ui.ctx().copy_text(shell.contents());
                }
                if ui
                    .add_enabled(
                        self.agent_job.is_none(),
                        egui::Button::new(t!("dock.fix_with_agent")).small(),
                    )
                    .on_hover_text(t!("dock.terminal.fix_tooltip"))
                    .clicked()
                {
                    fix = Some(shell.contents());
                }
                if ui
                    .add(crate::theme::compact(t!("dock.terminal.new_shell")))
                    .clicked()
                {
                    self.shell.terminal = None;
                    self.shell.error = None;
                    self.shell.focus = true;
                }
            }
        });
        if let Some(screen) = fix {
            let ctx = ui.ctx().clone();
            self.fix_error(&fixes::Source::Shell, &screen, &ctx);
        }
    }

    fn dock_content(&self, ui: &mut Ui) -> Option<DockClick> {
        match self.dock? {
            Dock::Process(stream) => {
                let log = self.execution.log(stream);
                if log.is_empty() && stream == Stream::Output {
                    ui.label(RichText::new(t!("dock.output.empty")).color(pal().muted));
                }
                if !log.is_empty() {
                    text_rows(ui, "dock-log", log);
                }
                if self
                    .execution
                    .active
                    .as_ref()
                    .is_some_and(|(active, _)| *active == stream)
                {
                    ui.spinner();
                }
                None
            }
            Dock::Usages => {
                if self.usages.is_empty() {
                    ui.label(t!("dock.usages.empty"));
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
                text_rows(ui, "dock-elastic", &self.elastic.result);
                None
            }
            Dock::Problems => self.problem_list(ui),
            Dock::Make => self.make_targets(ui).map(DockClick::Make),
            Dock::History | Dock::Branches | Dock::Tests | Dock::Debug | Dock::Sql | Dock::Http => {
                None
            }
        }
    }

    fn problem_list(&self, ui: &mut Ui) -> Option<DockClick> {
        let entries: Vec<_> = self.diagnostic_entries().collect();
        if entries.is_empty() {
            Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 10))
                .show(ui, |ui| ui.label(t!("dock.problems.empty")));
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
            clicked.title.context_menu(|ui| {
                if ui.button(t!("dock.fix_with_agent")).clicked() {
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
        let busy = self.execution.active.is_some();
        let mut action = None;
        for target in self.make.iter().flatten() {
            ui.horizontal(|ui| {
                let (rect, run) =
                    ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                if run.hovered() && !busy {
                    ui.painter().rect_filled(rect, 5.0, pal().hover);
                }
                let color = if busy { pal().muted } else { pal().green };
                paint_icon(ui, self.icon_atlas.as_ref(), 10, rect.center(), 12.0, color);
                if run.on_hover_text(format!("make {}", target.name)).clicked() && !busy {
                    action = Some(MakeAction::Run(target.name.clone()));
                }
                ui.label(RichText::new(&target.name).monospace().color(pal().ink));
                if !target.description.is_empty() {
                    ui.label(RichText::new(&target.description).color(pal().muted));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let link = RichText::new(format!("Makefile:{}", target.line + 1))
                        .monospace()
                        .size(11.5);
                    if ui.link(link).clicked() {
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
                    let busy = self.execution.active.is_some();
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
                    let input = ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.command_line)
                            .id(id)
                            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(3, 0)))
                            .font(egui::TextStyle::Monospace)
                            .hint_text(t!("dock.terminal.input_hint"))
                            .desired_width((ui.available_width() - 90.0).max(24.0)),
                    );
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    if busy {
                        if ui.add(crate::theme::compact(t!("common.stop"))).clicked() {
                            self.execution.stop();
                        }
                    } else {
                        let clean = self.command_line.trim().is_empty();
                        if !clean
                            && (ui
                                .add(crate::theme::compact(t!("dock.terminal.run")))
                                .clicked()
                                || enter)
                        {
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
                        } else if clean
                            && ui
                                .add(crate::theme::compact(t!("dock.terminal.clear")))
                                .clicked()
                        {
                            self.execution.clear(Stream::Terminal);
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
        ui.selectable_label(
            false,
            format!(
                "{}:{}:{}  {detail}",
                display.display(),
                location.range.start.line + 1,
                location.range.start.character + 1
            ),
        )
    }
}

enum MakeAction {
    Run(String),
    Open(usize),
}

/// What a click in the dock asks for, handled once the panel is drawn.
enum DockClick {
    Open(Location),
    /// Hand one problem, as `path:line: message`, to the agent.
    Fix(String),
    /// What a feature offers to do about its own problem.
    Module(crate::problems::Fix),
    /// Hand every error to the agent.
    FixAll,
    Make(MakeAction),
}

/// The dock's tabs in order: what each shows and its icon.
const DOCK_TABS: [(Dock, usize); 12] = [
    (Dock::Process(Stream::Terminal), 4),
    (Dock::Problems, 6),
    (Dock::History, 12),
    (Dock::Branches, 2),
    (Dock::Tests, 7),
    (Dock::Debug, 3),
    (Dock::Process(Stream::Output), 3),
    (Dock::Make, 10),
    (Dock::Elasticsearch, 3),
    (Dock::Http, 5),
    (Dock::Sql, 8),
    (Dock::Usages, 5),
];

/// The title of a dock tab.
fn dock_title(dock: Dock) -> Cow<'static, str> {
    match dock {
        Dock::Process(Stream::Terminal) => t!("rail.terminal"),
        Dock::Problems => t!("dock.tab.problems"),
        Dock::Tests => t!("dock.tab.tests"),
        Dock::Debug => t!("dock.tab.debug"),
        Dock::History => t!("dock.tab.history"),
        Dock::Branches => t!("dock.tab.branches"),
        Dock::Process(Stream::Output) => t!("dock.tab.output"),
        Dock::Make => Cow::Borrowed("Make"),
        Dock::Elasticsearch => t!("dock.tab.elastic"),
        Dock::Http => t!("dock.tab.http"),
        Dock::Sql => t!("dock.tab.sql"),
        Dock::Usages => t!("dock.tab.usages"),
    }
}

/// Line starts of a text, remembered while the text stays the same.
#[derive(Clone)]
struct LineIndex {
    key: (usize, u64),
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

/// Long output as one monospace label per line, drawing only the lines in view, with a
/// button that copies all of it. Lines are split once per change of the text.
fn text_rows(ui: &mut Ui, id: &str, text: &str) {
    if ui.add(crate::theme::compact(t!("common.copy"))).clicked() {
        ui.ctx().copy_text(text.to_owned());
    }
    let key = text_key(text);
    let slot = egui::Id::unique(id);
    let cached = ui.data(|data| data.get_temp::<LineIndex>(slot));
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
    ui.add_space(row_height * first as f32);
    for line in first..last {
        let end = starts.get(line + 1).copied().unwrap_or(text.len());
        let row = text[starts[line]..end].trim_end_matches(['\n', '\r']);
        let row = if row.is_empty() { " " } else { row };
        ui.add(
            egui::Label::new(RichText::new(row).monospace()).wrap_mode(egui::TextWrapMode::Extend),
        );
    }
    ui.add_space(row_height * total.saturating_sub(last) as f32);
}
