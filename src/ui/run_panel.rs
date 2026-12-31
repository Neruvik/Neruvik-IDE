//! The panel Run: what the project can run in one list with its states, and beside it the output
//! of the chosen one, or what is known about it before it runs.

mod details;
mod items;
mod list;

use crate::button::{ActionButton, IconButton};
use crate::dialog::{Answer, Confirm};
use crate::empty_state::EmptyState;
use crate::execution::{Key, RunId, Start, State};
use crate::output_links::Link;
use crate::panel_header::PanelHeader;
use crate::runs::{Memory, Problem, address, command_line, name_of, problem};
use crate::text_field::TextField;
use crate::theme::control;
use crate::tool_windows::{Edge, Panel};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Context, Dock, RunTarget, Ui, language, make, pal};
use egui::{Id, Modifiers, UiBuilder, vec2};
use items::{Item, Place};
use std::path::Path;

/// In a narrower panel the details are below the list, and the search too is below the header.
const WIDE: f32 = 640.0;
/// One that is this low has them beside each other, unless it is narrower than this.
const LOW: f32 = 340.0;
const LEAST: f32 = 440.0;
/// How far from the left the search begins in the header, and how wide it is.
const SEARCH_LEFT: f32 = 192.0;
const SEARCH: f32 = 230.0;

/// What is chosen, what was typed, and what the output of the shown run says.
#[derive(Default)]
pub(crate) struct RunPanel {
    pub(crate) memory: Memory,
    search: String,
    /// Chosen by the person. Without it, the run that was shown last is.
    chosen: Option<Key>,
    /// Bring the chosen row into view.
    reveal: bool,
    said: Option<Said>,
    arguments: Option<Arguments>,
}

/// What the output of a run says, as far as it was read.
struct Said {
    run: RunId,
    read: usize,
    ended: bool,
    address: Option<String>,
    problem: Option<Problem>,
    /// The target that make stopped at, with its exit code.
    stopped: Option<(String, Option<i32>)>,
}

/// The dialog for the arguments of one run.
struct Arguments {
    start: Start,
    text: String,
}

/// What the person asks for.
enum Act {
    Choose(Key, Option<RunId>),
    Start(Key, Option<RunId>),
    Stop(RunId),
    Fix(RunId),
    /// Takes the output of an ended run away.
    Close(RunId),
    Pin(String),
    Ask(String),
    Terminal(Key),
    Arguments(Key),
    Save(Key),
    /// A line of the Makefile, from 0.
    Definition(usize),
    Configure(Option<usize>),
    Browse(String),
    Link(Link),
}

impl App {
    /// Shows the output of a run in the panel.
    pub(crate) fn show_run(&mut self, id: RunId) {
        self.execution.runs.show(id);
        self.run_panel.chosen = None;
        self.run_panel.reveal = true;
        self.panels.show(Dock::Run);
    }

    /// Reads the targets of the Makefile again after it may have changed.
    pub(crate) fn read_make(&mut self) {
        if self.make.is_none() {
            let workspace = self.workspace.as_ref();
            self.make = workspace.map(|workspace| make::targets(workspace.root()));
        }
    }

    /// Whether something runs, or the last run failed: the dot of the button that opens the panel.
    pub(super) fn runs_news(&self) -> Option<State> {
        let runs = &self.execution.runs;
        if runs.going().next().is_some() {
            return Some(State::Running);
        }
        let last = runs.tabs().iter().max_by_key(|tab| tab.id);
        let state = last?.console.state();
        (state == State::Failed).then_some(state)
    }

    pub(super) fn run_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        self.read_make();
        let items = self.run_items();
        let wide = ui.available_width() >= WIDE;
        let mut act = self.run_header(ui, items.len(), wide);
        if items.is_empty() {
            let add = ActionButton::primary(t!("run_panel.add"));
            let empty = EmptyState::new(MenuIcon::Play, t!("run_panel.empty"));
            if empty
                .about(t!("run_panel.empty.about"))
                .action(add)
                .show(ui)
            {
                act = Some(Act::Configure(None));
            }
        } else {
            act = self.run_body(ui, &items, (wide, ctx)).or(act);
        }
        if let Some(act) = act {
            self.act_on_run(act, &items, ctx);
        }
    }

    /// The title with the number of things to run, the search, and the button for a new one.
    fn run_header(&mut self, ui: &mut Ui, count: usize, wide: bool) -> Option<Act> {
        let title = t!("run_panel.title");
        let mut act = None;
        let ((), beside) = PanelHeader::new(&title).count(count).show(ui, |ui| {
            let panel = Panel::Dock(Dock::Run);
            self.panel_buttons(ui, panel, &t!("dock.hide_tooltip"));
            if self.panels.setup(panel).slot.edge() == Edge::Bottom {
                self.maximize_button(ui);
            }
            let name = t!("run_panel.new.tooltip");
            let new = if wide {
                ui.add_space(6.0);
                let button = ActionButton::secondary(t!("run_panel.new")).icon(MenuIcon::Plus);
                ui.add(button.toolbar()).on_hover_text(name)
            } else {
                ui.add(IconButton::new(MenuIcon::Plus, name))
            };
            if new.clicked() {
                act = Some(Act::Configure(None));
            }
        });
        if wide {
            let left = (ui.min_rect().left() + SEARCH_LEFT).max(beside.left());
            let place = beside.with_min_x(left);
            let builder = UiBuilder::new()
                .max_rect(place)
                .layout(egui::Layout::left_to_right(egui::Align::Center));
            let width = SEARCH.min(place.width());
            ui.scope_builder(builder, |ui| self.run_search(ui, width));
        } else {
            let margin = egui::Margin::symmetric(12, 8);
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                let width = ui.available_width();
                self.run_search(ui, width);
            });
        }
        act
    }

    fn search_id() -> Id {
        Id::unique("run-search")
    }

    fn run_search(&mut self, ui: &mut Ui, width: f32) {
        let field = TextField::search(&mut self.run_panel.search)
            .hint(t!("run_panel.search"))
            .name(t!("run_panel.search"))
            .id(Self::search_id())
            .width(width)
            .toolbar();
        if ui.add(field).changed() {
            self.run_panel.reveal = true;
        }
    }

    /// The list and the details of the chosen one.
    fn run_body(
        &mut self,
        ui: &mut Ui,
        items: &[Item],
        (wide, ctx): (bool, &Context),
    ) -> Option<Act> {
        let rows = items::rows(items, &self.run_panel.search);
        let chosen = self.chosen_item(items, &rows);
        let mut act = None;
        let rect = ui.available_rect_before_wrap();
        let wide = wide || (rect.height() < LOW && rect.width() >= LEAST);
        let line = egui::Stroke::new(1.0_f32, pal().line);
        let id = ui.scope_id().with(("run-list", wide));
        let frame = egui::Frame::new().fill(pal().side);
        if wide {
            let list = egui::Panel::left(id)
                .frame(frame)
                .show_separator_line(false)
                .resizable(true)
                .default_size((rect.width() * 0.433).min(460.0))
                .size_range(180.0..=rect.width() - 240.0)
                .show(ui, |ui| act = self.run_list(ui, items, &rows, chosen));
            let edge = list.response.rect;
            ui.painter().vline(edge.right(), edge.y_range(), line);
        } else {
            let list = egui::Panel::top(id)
                .frame(frame)
                .show_separator_line(false)
                .resizable(true)
                .default_size(rect.height() * 0.48)
                .size_range(60.0..=(rect.height() - 90.0).max(61.0))
                .show(ui, |ui| act = self.run_list(ui, items, &rows, chosen));
            let edge = list.response.rect;
            ui.painter().hline(edge.x_range(), edge.bottom(), line);
        }
        let Some(item) = chosen.map(|at| &items[at]) else {
            return act;
        };
        if let Some(run) = item.run {
            self.listen_to(run);
        }
        let shown = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal().base))
            .show(ui, |ui| self.run_details(ui, item, ctx));
        shown.inner.or(act)
    }

    /// The chosen item: by the person, or the one whose run is shown, or the first in the list.
    fn chosen_item(&self, items: &[Item], rows: &[items::Row]) -> Option<usize> {
        let listed = || {
            rows.iter().filter_map(|row| match row {
                items::Row::Item(at) => Some(*at),
                items::Row::Caption(..) => None,
            })
        };
        let list = self.workspace.as_ref().map_or(&[][..], |it| &it.runs);
        let shown = self.execution.runs.shown().map(|tab| tab.id);
        let chosen = self.run_panel.chosen.as_ref();
        let found = match chosen {
            Some(key) => listed().find(|at| items[*at].key.is(key, list)),
            None => listed().find(|at| shown.is_some() && items[*at].run == shown),
        };
        found.or_else(|| listed().next())
    }

    /// Reads what the output of a run says, as far as it is new.
    fn listen_to(&mut self, id: RunId) {
        let Some(tab) = self.execution.runs.tab(id) else {
            return;
        };
        let log = tab.console.log();
        let ended = !tab.console.is_active();
        let said = self.run_panel.said.take().filter(|said| said.run == id);
        let mut said = said.unwrap_or(Said {
            run: id,
            read: 0,
            ended: false,
            address: None,
            problem: None,
            stopped: None,
        });
        if said.address.is_none() && said.read != log.len() {
            // An address can begin in what was read before. The log loses its start when it is long.
            let from = if said.read < log.len() { said.read } else { 0 };
            let from = log[..from].rfind('\n').map_or(0, |at| at + 1);
            said.address = address(&log[from..]);
        }
        said.read = log.len();
        if ended && !said.ended {
            said.ended = true;
            if tab.console.state() == State::Failed {
                said.stopped = make::stopped_at(log);
                let files = self.workspace.as_ref().map(|it| (it.root(), &it.files));
                let directory = Path::new(&tab.what.config.directory);
                let resolve = |path: &str| {
                    let (root, files) = files?;
                    let path = Path::new(path);
                    let path = path.strip_prefix(root).unwrap_or(path);
                    let path = path.strip_prefix(".").unwrap_or(path);
                    let below = directory.strip_prefix(".").unwrap_or(directory).join(path);
                    let known = files
                        .iter()
                        .find(|file| **file == below || **file == path)?;
                    // As links have it, also on Windows.
                    let parts = known.iter().map(|part| part.to_string_lossy());
                    Some(parts.collect::<Vec<_>>().join("/"))
                };
                said.problem = problem(log, &resolve);
            }
        }
        self.run_panel.said = Some(said);
    }

    fn act_on_run(&mut self, act: Act, items: &[Item], ctx: &Context) {
        let item = |key: &Key| items.iter().find(|item| item.key == *key);
        match act {
            Act::Choose(key, run) => {
                self.run_panel.chosen = run.is_none().then_some(key);
                if let Some(run) = run {
                    self.execution.runs.show(run);
                }
            }
            Act::Start(key, run) => self.start_item(&key, run, ctx),
            Act::Stop(run) => self.execution.runs.stop_for_good(run),
            Act::Fix(run) => self.fix_run(run, ctx),
            Act::Close(run) => {
                let key = self.execution.runs.tab(run).map(|tab| tab.what.key.clone());
                self.close_run(run);
                self.run_panel.chosen = key;
            }
            Act::Pin(name) => {
                self.run_panel.memory.pin(&name);
                self.run_panel.reveal = true;
                self.persist_session();
            }
            Act::Ask(name) => {
                self.run_panel.memory.ask(&name);
                self.persist_session();
            }
            Act::Terminal(key) => {
                if let Some(item) = item(&key) {
                    self.shell.interactive = true;
                    self.shell.typed = Some(item.command.clone());
                    self.show_panel(Dock::Terminal.into());
                }
            }
            Act::Arguments(key) => {
                if let Some(item) = item(&key) {
                    let start = Start::new(key, item.config.clone());
                    let text = String::new();
                    self.run_panel.arguments = Some(Arguments { start, text });
                }
            }
            Act::Save(key) => {
                if let Some(item) = item(&key) {
                    self.open_run_editor();
                    if let Some(editor) = &mut self.run_editor {
                        editor.take(item.config.clone());
                    }
                }
            }
            Act::Definition(line) => {
                self.panels.maximized = false;
                let position = language::Position { line, character: 0 };
                self.open_at(Path::new("Makefile"), position);
            }
            Act::Configure(index) => {
                self.panels.maximized = false;
                self.open_run_editor();
                if let (Some(editor), Some(index)) = (&mut self.run_editor, index) {
                    editor.choose(index);
                }
            }
            Act::Browse(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            Act::Link(link) => {
                let tab = self.execution.runs.shown_mut();
                let links = tab.and_then(|tab| tab.console.linked().1);
                let there = links.is_some_and(|links| links.leads(&link));
                self.open_link(&link, there);
            }
        }
    }

    /// Starts what a row stands for. One that is not in the project any more starts as it was.
    fn start_item(&mut self, key: &Key, run: Option<RunId>, ctx: &Context) {
        let list = self.workspace.as_ref().map_or(&[][..], |it| &it.runs);
        let configured = match key {
            Key::Config(chosen) => chosen.position(list),
            Key::Make(_) | Key::Script(_) => None,
        };
        match (key, configured, run) {
            (_, Some(at), None) => self.launch_config(RunTarget::Configured(at), ctx),
            (Key::Make(target), _, None) => {
                let target = target.clone();
                self.run_make(&target, ctx);
            }
            (_, _, Some(run)) => self.run_again(run, ctx),
            _ => {}
        }
    }

    /// The questions of the panel: the arguments of a run, and whether to start one that asks.
    pub(crate) fn run_dialogs(&mut self, ctx: &Context) {
        if let Some(arguments) = &mut self.run_panel.arguments {
            let name = arguments.start.config.name.clone();
            let dialog = Confirm::new(
                "run-arguments",
                t!("run_panel.arguments.title", name = name),
                t!("run_panel.run"),
            );
            let answer = dialog.icon(MenuIcon::Play).show_form(ctx, |ui, form| {
                ui.label(t!("run_panel.arguments.text"));
                ui.add_space(8.0);
                let width = ui.available_width();
                let field = TextField::new(&mut arguments.text).code().width(width);
                form.line(ui, field.name(t!("run_panel.arguments.name")));
            });
            if let Some(answer) = answer
                && let Some(Arguments { mut start, text }) = self.run_panel.arguments.take()
                && answer == Answer::Confirm
            {
                let args = &mut start.config.args;
                *args = format!("{args} {}", text.trim()).trim().to_owned();
                self.start_run(start, ctx);
            }
        }
        let Some(start) = &self.execution.runs.confirming else {
            return;
        };
        let title = t!("run_panel.confirm.title", name = start.config.name);
        let dialog = Confirm::new("run-confirm", title, t!("run_panel.run"));
        let answer = dialog
            .caution()
            .icon(MenuIcon::ShieldCheck)
            .show(ctx, |ui| {
                ui.label(t!("run_panel.confirm.text"));
                let words = [start.config.program.as_str(), &start.config.args];
                let command = egui::RichText::new(words.join(" ")).monospace();
                ui.label(command.color(pal().muted));
            });
        if let Some(answer) = answer
            && let Some(start) = self.execution.runs.confirming.take()
            && answer == Answer::Confirm
        {
            self.begin_run(start, true, ctx);
        }
    }

    fn run_items(&self) -> Vec<Item> {
        let Some(workspace) = &self.workspace else {
            return Vec::new();
        };
        let memory = &self.run_panel.memory;
        let runs = &self.execution.runs;
        let mut items: Vec<Item> = Vec::new();
        for target in self.make.iter().flatten() {
            let key = Key::Make(target.name.clone());
            let config = crate::runs::start::make_config(&target.name);
            let place = Place::Makefile(target.line);
            let about = target.description.clone();
            items.push(Item::new(key, target.name.clone(), about, config, place));
        }
        for (at, config) in workspace.runs.iter().enumerate() {
            let key = Key::Config(crate::runs::Chosen::of(config));
            let place = Place::Configuration(at);
            let name = config.name.clone();
            let mut item = Item::new(key, name, String::new(), config.clone(), place);
            let target = self.place_name(config.target.as_deref());
            item.about = format!("{} · {target}", item.command);
            items.push(item);
        }
        // Each other run of the same thing has a row below, and so has what is not in a list.
        for item in &mut items {
            item.run = runs.first(&item.key, &workspace.runs).map(|tab| tab.id);
        }
        for tab in runs.tabs() {
            if items.iter().any(|item| item.run == Some(tab.id)) {
                continue;
            }
            let mut item = Item::new(
                tab.what.key.clone(),
                tab.title(),
                String::new(),
                tab.what.config.clone(),
                Place::Gone,
            );
            item.run = Some(tab.id);
            item.about.clone_from(&item.command);
            items.push(item);
        }
        for item in &mut items {
            item.pinned = memory
                .pinned(&item.id)
                .filter(|_| item.place != Place::Gone);
            item.asks = memory.asks(&item.id);
            item.past = memory.of(&item.id).to_vec();
            if let Some(tab) = item.run.and_then(|run| runs.tab(run)) {
                item.state = Some(tab.console.state());
                item.time = tab.console.time();
                item.restarts = runs.waits_to_restart(tab.id);
                item.fixed = self.is_being_fixed(tab.id);
                item.tests = tab.tests.is_some();
            }
        }
        items
    }
}

/// A click on a list gives it the keyboard; ⌘/Ctrl+F in it goes to the search.
fn find_pressed(ui: &Ui) -> bool {
    ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, egui::Key::F))
}

/// The height of the rows with buttons in the details.
const BUTTONS: f32 = control::TOOLBAR;

fn buttons_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), BUTTONS);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, add);
}

#[cfg(test)]
mod tests;
