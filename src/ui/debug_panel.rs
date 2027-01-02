//! The panel Debug: what the program does and how it goes on are in its header, and below are the
//! call stack, the variables and the output. Without a program it lists the breakpoints.

mod columns;
mod listening;
mod notes;
mod points;

use crate::button::{ActionButton, IconButton, paint_spinner};
use crate::chrome::bottom_border;
use crate::debugger::{Breakpoint, Exceptions, NewWatch, Question, Session, State, Target};
use crate::empty_state::EmptyState;
use crate::link::Link;
use crate::message::Message;
use crate::panel_header::PanelHeader;
use crate::section::SectionHeader;
use crate::theme::{badge, control, text};
use crate::tool_windows::{Edge, Panel};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{App, Context, Dock, Ui, name, pal};
use columns::{output, question, stack, title, variables};
use egui::{
    Align, FontId, Frame, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers, Pos2, Rect,
    RichText, Sense, Stroke, UiBuilder, pos2, vec2,
};
use points::{Point, Points};
use std::path::PathBuf;
use std::time::Duration;

/// In less width the steps are below the title, and the parts below each other.
const WIDE: f32 = 620.0;
/// The bar with the steps, when they have one.
const BAR: f32 = 40.0;
/// The call stack and the output at first.
const SIDE: f32 = 236.0;
/// What a part keeps when the others are made wider.
const LEAST: f32 = 130.0;

/// What a person asked for.
enum Click {
    Start,
    /// Waits for programs of others.
    Listen,
    /// Does not tell of this program of nobody again.
    HideStranger,
    /// Opens the run targets, whose paths make it a program of this project.
    Targets,
    /// Opens the page of the debugger in the settings.
    Page,
    Command(&'static str),
    Stop,
    Frame(usize),
    /// Shows the file of the chosen frame again.
    Show,
    /// Shows or hides the frames that are not of the project.
    Outside,
    Toggle(usize),
    /// Goes to a breakpoint, or takes it away.
    Open(PathBuf, usize),
    Clear(PathBuf, usize),
    /// Turns a breakpoint on or off.
    Switch(PathBuf, usize),
    Settings(PathBuf, usize, Pos2),
    /// Shows the breakpoints in place of the call stack, or not.
    List(bool),
    Exceptions(Exceptions),
    /// A class of exceptions that is typed. None ends it.
    NewClass(Option<String>),
    AddClass(String),
    /// Opens a variable for a new value, which is typed, taken or given up.
    Edit(usize),
    Typed(String),
    Change,
    Leave,
    /// A watched expression that is typed. None ends it.
    NewWatch(Option<NewWatch>),
    /// Watches an expression, in place of another one.
    Watch(Option<String>, String),
    Unwatch(String),
    /// What is typed below the output, and what is to be calculated.
    Question(Question),
    Ask,
}

/// What the header says about the program.
#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Waits,
    Runs,
    Stopped,
    Ended,
}

impl App {
    /// The header and the content of the panel.
    pub(super) fn debug_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.ask_debug_plugins(ctx);
        let wide = ui.available_width() >= WIDE;
        let mut click = self.debug_header(ui, wide);
        if let Some(error) = &self.debugger.error {
            Frame::new()
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    Message::error(error).code().highest(160.0).show(ui)
                });
        }
        click = self.debug_body(ui, wide).or(click);
        if let Some(click) = click {
            self.debug_click(click, ctx);
        }
    }

    fn debug_click(&mut self, click: Click, ctx: &Context) {
        match click {
            Click::Start => self.start_debugging(ctx),
            Click::Targets => self.open_run_editor(),
            Click::Page => self.open_debugger_page(),
            Click::HideStranger => {
                if let Some(session) = &mut self.debugger.session {
                    session.hide_stranger();
                }
            }
            Click::Listen => self.listen_for_programs(ctx),
            Click::NewWatch(watch) => self.debugger.new_watch = watch,
            Click::Question(question) => self.debugger.question = question,
            Click::Ask => {
                let question = self.debugger.question.send();
                if let (Some(question), Some(session)) = (question, &mut self.debugger.session) {
                    session.ask(&question);
                }
            }
            Click::Unwatch(watch) => {
                self.debugger.watches.retain(|it| *it != watch);
                self.watches_changed();
            }
            Click::Watch(old, watch) => {
                let debugger = &mut self.debugger;
                debugger.new_watch = None;
                let watches = &mut debugger.watches;
                let at = watches.iter().position(|it| Some(it) == old.as_ref());
                if !watches.contains(&watch) {
                    match at {
                        Some(at) => watches[at] = watch,
                        None => watches.push(watch),
                    }
                }
                self.watches_changed();
            }
            Click::Stop => {
                self.debugger.stop_preparing();
                if let Some(session) = &mut self.debugger.session {
                    session.stop();
                    // Nothing has ended that could start again.
                    if session.listens.is_some() {
                        self.debugger.session = None;
                    }
                }
            }
            Click::Show => self.show_frame(),
            Click::Outside => self.debugger.outside ^= true,
            Click::Open(path, line) => {
                let position = crate::language::Position { line, character: 0 };
                self.open_at(&path, position);
            }
            Click::Clear(path, line) => self.toggle_breakpoint(&path, line),
            Click::Switch(path, line) => {
                let breakpoint = self.debugger.breakpoint(&path, line).cloned();
                let breakpoint = breakpoint.map(|breakpoint| Breakpoint {
                    off: !breakpoint.off,
                    ..breakpoint
                });
                self.change_breakpoint(&path, line, breakpoint);
            }
            Click::Settings(path, line, at) => self.breakpoint_settings(&path, line, at),
            Click::List(list) => self.debugger.lists_breakpoints = list,
            Click::NewClass(class) => self.debugger.new_class = class,
            Click::AddClass(class) => {
                self.debugger.new_class = None;
                self.debugger.exceptions.classes.insert(class, true);
                self.exceptions_changed();
            }
            Click::Exceptions(exceptions) => {
                self.debugger.exceptions = exceptions;
                self.exceptions_changed();
            }
            _ => {
                let Some(session) = self.debugger.session.as_mut() else {
                    return;
                };
                match click {
                    Click::Command(command) => session.command(command),
                    Click::Toggle(index) => session.press(index),
                    Click::Edit(index) => session.edit(index),
                    Click::Change => session.change(),
                    Click::Leave => session.edit = None,
                    Click::Typed(text) => {
                        if let Some(edit) = &mut session.edit {
                            edit.text = text;
                            edit.fresh = false;
                        }
                    }
                    Click::Frame(index) => {
                        session.select_frame(index);
                        self.show_frame();
                    }
                    _ => {}
                }
            }
        }
    }

    fn mood(&self) -> Option<Mood> {
        if self.debugger.is_preparing() {
            return Some(Mood::Waits);
        }
        let session = self.debugger.session.as_ref()?;
        Some(match session.state {
            State::Starting => Mood::Waits,
            State::Running => Mood::Runs,
            State::Stopped { .. } => Mood::Stopped,
            State::Ended(_) => Mood::Ended,
        })
    }

    /// The title, what the program does, the steps, and the buttons that every panel has.
    fn debug_header(&mut self, ui: &mut Ui, wide: bool) -> Option<Click> {
        let mood = self.mood();
        let pauses = self
            .debugger
            .session
            .as_ref()
            .is_none_or(|session| session.abilities.pauses);
        let panel = Panel::Dock(Dock::Debug);
        let mut click = None;
        let name = t!("dock.tab.debug");
        let ((), beside) = PanelHeader::new(&name).show(ui, |ui| {
            self.panel_buttons(ui, panel, &t!("dock.hide_tooltip"));
            if self.panels.setup(panel).slot.edge() == Edge::Bottom {
                self.maximize_button(ui);
            }
            if let Some(mood) = mood.filter(|_| wide) {
                ui.add_space(8.0);
                let middle = ui.cursor().center().y;
                let right = ui.cursor().right();
                let line = egui::Rangef::new(middle - 7.0, middle + 7.0);
                ui.painter()
                    .vline(right, line, Stroke::new(1.0_f32, pal().line));
                ui.add_space(8.0);
                click = steps(ui, mood, pauses, true);
            }
        });
        if let Some(mood) = mood {
            let place = UiBuilder::new()
                .id_salt("debug-state")
                .max_rect(beside)
                .layout(Layout::left_to_right(Align::Center));
            let mut ui = ui.new_child(place);
            ui.set_clip_rect(beside.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.x = 10.0;
            click = self.state(&mut ui, mood).or(click);
        }
        if let Some(mood) = mood.filter(|_| !wide) {
            let size = vec2(ui.available_width(), BAR);
            let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
            bottom_border(ui, bar, pal().line);
            let place = UiBuilder::new()
                .id_salt("debug-steps")
                .max_rect(bar.shrink2(vec2(8.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center));
            click = steps(&mut ui.new_child(place), mood, pauses, false).or(click);
        }
        click
    }

    /// The state on a pill, and the place where the program is.
    fn state(&self, ui: &mut Ui, mood: Mood) -> Option<Click> {
        let small = |text: String| {
            let text = RichText::new(text).size(text::SMALL).color(pal().muted);
            Label::new(text).truncate()
        };
        let Some(session) = self
            .debugger
            .session
            .as_ref()
            .filter(|_| !self.debugger.is_preparing())
        else {
            let word = if self.debugger.is_building() {
                t!("debug_panel.status.building")
            } else {
                t!("debug_panel.status.starting")
            };
            pill(ui, mood, &word);
            return None;
        };
        match &session.state {
            State::Starting => pill(ui, mood, &t!("debug_panel.status.starting")),
            State::Running if let Some(port) = session.listens => {
                pill(ui, mood, &t!("debug_panel.status.listening"));
                let port = listening::port_of(port, &session.sharing);
                ui.add(small(port.clone())).on_hover_text(port);
            }
            State::Running => {
                pill(ui, mood, &t!("debug_panel.status.running"));
                let seconds = session.since.elapsed().as_secs();
                ui.add(small(format!("{} \u{b7} {seconds} s", session.program)));
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            State::Stopped { reason, about, .. } => {
                pill(ui, mood, &t!("debug_panel.status.stopped"));
                let frame = session.frames.get(session.frame);
                let place = frame.and_then(columns::place_of);
                let clicked = place.is_some_and(|place| ui.add(Link::new(place).code()).clicked());
                if !matches!(reason.as_str(), "breakpoint" | "step" | "pause") {
                    let about = if about.is_empty() { reason } else { about };
                    ui.add(small(about.clone())).on_hover_text(about);
                }
                return clicked.then_some(Click::Show);
            }
            State::Ended(why) => {
                pill(ui, mood, &t!("debug_panel.status.ended"));
                ui.add(small(why.clone()));
            }
        }
        None
    }

    fn debug_body(&mut self, ui: &mut Ui, wide: bool) -> Option<Click> {
        match self.mood() {
            None if self.debugger.error.is_some() && self.debugger.breakpoints.is_empty() => None,
            None => self.breakpoints(ui, wide),
            Some(Mood::Stopped) => {
                let outside = self.debugger.outside;
                let points = self.points();
                let session = self.debugger.session.as_ref()?;
                if wide {
                    beside(ui, session, outside, &points)
                } else {
                    below(ui, session, outside, &points)
                }
            }
            Some(Mood::Runs) if let Some(port) = self.listens() => self.listening(ui, wide, port),
            Some(mood) => {
                let session = self
                    .debugger
                    .session
                    .as_ref()
                    .filter(|_| !self.debugger.is_preparing());
                if let Some(session) = session {
                    running(ui, session, mood);
                }
                None
            }
        }
    }

    fn listens(&self) -> Option<u16> {
        self.debugger.session.as_ref()?.listens
    }

    /// The list of the breakpoints at the side, or above the rest.
    fn breakpoint_list(&mut self, ui: &mut Ui, wide: bool) -> Option<Click> {
        let list = self.points();
        let mut click = None;
        if !list.rows.is_empty() || list.exceptions.is_some() {
            let mut contents = |ui: &mut Ui| {
                let count = list.rows.len();
                title(ui, &t!("debug_panel.breakpoints"), Some(count), "");
                egui::ScrollArea::vertical()
                    .id_salt("debug-breakpoints")
                    .auto_shrink([false, false])
                    .show(ui, |ui| click = points::rows(ui, &list));
            };
            let size = ui.available_size();
            if wide {
                column(ui, "debug-breakpoint-list", false, size.x, contents);
            } else {
                let room = vec2(size.x, size.y / 2.0);
                let rect = Rect::from_min_size(ui.cursor().min, room);
                ui.allocate_rect(rect, Sense::hover());
                contents(&mut ui.new_child(UiBuilder::new().max_rect(rect)));
            }
        }
        click
    }

    /// The breakpoints, and the buttons that start.
    fn breakpoints(&mut self, ui: &mut Ui, wide: bool) -> Option<Click> {
        let click = self.breakpoint_list(ui, wide);
        let listens = self.listener().is_some();
        let target = self.debug_target();
        let empty = EmptyState::new(MenuIcon::Bug, t!("debug_panel.nothing")).wide();
        let listen = || ActionButton::secondary(t!("debug_panel.listen"));
        let empty = match &target {
            Ok(target) => {
                let what = match target {
                    Target::Other(path, _) | Target::Plugin(path, _) => name(path),
                    Target::Project(_) => t!("debug_panel.project").into_owned(),
                };
                let start = ActionButton::primary(t!("debug_panel.start", name = what));
                let keys = KeyboardShortcut::new(Modifiers::NONE, Key::F5);
                let keys = ui.ctx().format_shortcut(&keys);
                let empty = empty.action(start.icon(MenuIcon::Play));
                if listens {
                    empty
                        .about(t!("debug_panel.listen.hint"))
                        .other(listen())
                        .note(t!("debug_panel.listen.keys", keys = keys))
                } else {
                    empty.about(t!("debug_panel.hint", keys = keys))
                }
            }
            Err(_) if listens => empty.about(t!("debug_panel.listen.hint")).other(listen()),
            Err(error) => empty.about(error),
        };
        let pressed = empty.show_both(ui);
        let pressed = pressed.map(|other| if other { Click::Listen } else { Click::Start });
        pressed.or(click)
    }

    /// The breakpoints, and the exceptions when the program can stop at them.
    fn points(&mut self) -> Points {
        let session = self.debugger.session.as_ref();
        let session = session.filter(|_| self.debugger.active());
        let target = self.debug_target();
        let about = match (session, &target) {
            (Some(session), _) => Some(&session.about),
            (None, Ok(Target::Plugin(_, found) | Target::Project(found))) => Some(&found.debugger),
            (None, _) => None,
        };
        let about = about.cloned().unwrap_or_default();
        Points {
            rows: self.breakpoint_lines(),
            exceptions: about
                .exceptions
                .is_some()
                .then(|| self.debugger.exceptions.clone()),
            about,
            new_class: self.debugger.new_class.clone(),
            new_watch: self.debugger.new_watch.clone(),
            question: self.debugger.question.clone(),
            listed: self.debugger.lists_breakpoints,
        }
    }

    /// Each breakpoint with its file, its line and the code there.
    fn breakpoint_lines(&mut self) -> Vec<Point> {
        let root = self.workspace.as_ref().map(crate::Workspace::root);
        let mut found = Vec::new();
        for (path, lines) in &self.debugger.breakpoints {
            if lines.is_empty() {
                continue;
            }
            let tab = self.tabs.iter().find(|tab| tab.relative == *path);
            let texts = &mut self.debugger.texts;
            if tab.is_none() && !texts.contains_key(path) {
                let text = root.and_then(|root| std::fs::read_to_string(root.join(path)).ok());
                let text = text.unwrap_or_default();
                let text = text.lines().map(str::to_owned).collect();
                texts.insert(path.clone(), text);
            }
            for (line, breakpoint) in lines {
                let code = match tab {
                    Some(tab) => tab.text.lines().nth(*line),
                    None => texts[path].get(*line).map(String::as_str),
                };
                let code = code.unwrap_or_default().trim().to_owned();
                found.push(Point {
                    path: path.clone(),
                    line: *line,
                    code,
                    breakpoint: breakpoint.clone(),
                });
            }
        }
        found
    }
}

/// The buttons for what the program does next. They never change their places.
fn steps(ui: &mut Ui, mood: Mood, pauses: bool, from_right: bool) -> Option<Click> {
    let (stopped, runs) = (mood == Mood::Stopped, mood == Mood::Runs);
    let plain = |key| KeyboardShortcut::new(Modifiers::NONE, key);
    let shift = |key| KeyboardShortcut::new(Modifiers::SHIFT, key);
    let go = if mood == Mood::Ended {
        t!("debug_panel.again")
    } else {
        t!("debug_panel.continue")
    };
    let go = IconButton::new(MenuIcon::Play, go).shortcut(plain(Key::F5));
    let step = |icon, name, key| IconButton::new(icon, name).shortcut(key).enabled(stopped);
    let stop = IconButton::new(MenuIcon::Stop, t!("debug_panel.stop"));
    let stop = stop.shortcut(shift(Key::F5));
    let live = mood != Mood::Ended;
    let pause = if pauses {
        t!("debug_panel.pause")
    } else {
        t!("debug_panel.pause.never")
    };
    let mut buttons = [
        (
            Click::Start,
            if stopped {
                go.primary()
            } else {
                go.enabled(mood == Mood::Ended)
            },
        ),
        (
            Click::Command("next"),
            step(
                MenuIcon::StepOver,
                t!("debug_panel.step_over"),
                plain(Key::F10),
            ),
        ),
        (
            Click::Command("stepIn"),
            step(
                MenuIcon::StepInto,
                t!("debug_panel.step_into"),
                plain(Key::F11),
            ),
        ),
        (
            Click::Command("stepOut"),
            step(
                MenuIcon::StepOut,
                t!("debug_panel.step_out"),
                shift(Key::F11),
            ),
        ),
        (
            Click::Command("pause"),
            IconButton::new(MenuIcon::Pause, pause).enabled(runs && pauses),
        ),
        (
            Click::Stop,
            if live { stop.tint(pal().error) } else { stop }.enabled(live),
        ),
    ];
    if from_right {
        buttons.reverse();
    }
    ui.spacing_mut().item_spacing.x = 2.0;
    let mut click = None;
    for (what, button) in buttons {
        if ui.add(button).clicked() {
            click = Some(what);
        }
    }
    click
}

/// A word about the program, with an icon, so that the color is not alone.
fn pill(ui: &mut Ui, mood: Mood, word: &str) {
    let (ink, fill) = match mood {
        Mood::Stopped => (pal().amber, pal().amber.gamma_multiply(0.16)),
        Mood::Runs | Mood::Waits => (pal().active_ink, pal().active),
        Mood::Ended => (pal().muted, pal().soft_line),
    };
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, ink);
    let word = super::parts::text(ui, word, format, f32::INFINITY);
    let icon = if mood == Mood::Ended { 0.0 } else { 18.0 };
    let size = vec2(
        word.size().x + icon + 2.0 * badge::PADDING,
        badge::HEIGHT + 2.0,
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, word.text()));
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    let left = rect.left() + badge::PADDING;
    let center = pos2(left + 5.0, rect.center().y);
    match mood {
        Mood::Stopped => {
            let place = Rect::from_center_size(center, vec2(12.0, 12.0));
            menu_icons::paint(ui, place, MenuIcon::Pause, ink);
        }
        Mood::Runs | Mood::Waits => paint_spinner(ui, center, ink),
        Mood::Ended => {}
    }
    super::parts::paint_text(ui, &word, left + icon, rect.center().y);
}

/// A column whose inner border can be dragged, as high as the panel.
fn column(ui: &mut Ui, id: &str, right: bool, room: f32, contents: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with(id);
    let panel = if right {
        egui::Panel::right(id)
    } else {
        egui::Panel::left(id)
    };
    let most = (room / 2.0 - LEAST / 2.0).max(LEAST + 1.0);
    let shown = panel
        .frame(Frame::new().fill(pal().side))
        .show_separator_line(false)
        .resizable(true)
        .default_size(SIDE.min(room / 3.0))
        .size_range(LEAST..=most)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            contents(ui);
        });
    let rect = shown.response.rect;
    let edge = if right { rect.left() } else { rect.right() };
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter().vline(edge, rect.y_range(), line);
}

/// The call stack, the variables and the output beside each other.
fn beside(ui: &mut Ui, session: &Session, outside: bool, points: &Points) -> Option<Click> {
    let (mut frame, mut variable, mut tab, mut asked) = (None, None, None, None);
    let room = ui.available_width();
    column(ui, "debug-stack", false, room, |ui| {
        let own = session.frames.iter().filter(|frame| frame.own);
        let titles = [
            (t!("debug_panel.call_stack"), own.count()),
            (t!("debug_panel.breakpoints.short"), points.rows.len()),
        ];
        tab = points::titles(ui, &titles, usize::from(points.listed));
        egui::ScrollArea::vertical()
            .id_salt("debug-stack")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                frame = if points.listed {
                    points::rows(ui, points)
                } else {
                    stack(ui, session, outside)
                };
            });
    });
    column(ui, "debug-output", true, room, |ui| {
        title(ui, &t!("debug_panel.output"), None, &session.program);
        let whole = ui.available_rect_before_wrap();
        let (text, foot) = whole.split_top_bottom_at_y(whole.bottom() - columns::QUESTION);
        let place = UiBuilder::new().max_rect(text).id_salt("debug-output");
        output(&mut ui.new_child(place), session, true);
        let place = UiBuilder::new().max_rect(foot).id_salt("debug-question");
        asked = question(&mut ui.new_child(place), points);
        ui.allocate_rect(whole, Sense::hover());
    });
    egui::CentralPanel::default()
        .frame(Frame::new().fill(pal().base))
        .show(ui, |ui| {
            let function = session.frames.get(session.frame);
            let function = function.map_or("", |frame| frame.name.as_str());
            title(ui, &t!("debug_panel.variables"), None, function);
            egui::ScrollArea::vertical()
                .id_salt("debug-variables")
                .auto_shrink([false, false])
                .show(ui, |ui| variable = variables(ui, session, points));
        });
    let tab = tab.map(|tab| Click::List(tab == 1));
    frame.or(variable).or(tab).or(asked)
}

/// The same below each other, in sections that fold.
fn below(ui: &mut Ui, session: &Session, outside: bool, points: &Points) -> Option<Click> {
    let mut click = None;
    egui::ScrollArea::vertical()
        .id_salt("debug-sections")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let own = session.frames.iter().filter(|frame| frame.own);
            let header = SectionHeader::new(t!("debug_panel.call_stack")).count(own.count());
            let frame = header.fold(ui, "debug-stack", true, |ui| stack(ui, session, outside));
            let header = SectionHeader::new(t!("debug_panel.variables"));
            let variable = header.fold(ui, "debug-variables", true, |ui| {
                variables(ui, session, points)
            });
            click = frame.flatten().or(variable.flatten());
            let header = SectionHeader::new(t!("debug_panel.output")).note(&session.program);
            let asked = header.fold(ui, "debug-output", true, |ui| {
                output(ui, session, false);
                question(ui, points)
            });
            click = click.take().or(asked.flatten());
            let header = SectionHeader::new(t!("debug_panel.breakpoints")).count(points.rows.len());
            let point = header.fold(ui, "debug-points", false, |ui| points::rows(ui, points));
            click = click.take().or(point.flatten());
        });
    click
}

/// There is nothing to inspect, so the output has the whole width.
fn running(ui: &mut Ui, session: &Session, mood: Mood) {
    title(ui, &t!("debug_panel.output"), None, "");
    let whole = ui.available_rect_before_wrap();
    let foot = if mood == Mood::Ended { 0.0 } else { 34.0 };
    let (text, foot) = whole.split_top_bottom_at_y(whole.bottom() - foot);
    let place = UiBuilder::new().max_rect(text).id_salt("debug-output");
    output(&mut ui.new_child(place), session, true);
    if mood != Mood::Ended {
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(foot.x_range(), foot.top(), line);
        let icon = pos2(foot.left() + 20.0, foot.center().y);
        let icon = Rect::from_center_size(icon, vec2(control::ICON, control::ICON) * 0.9);
        menu_icons::paint(ui, icon, MenuIcon::CircleInfo, pal().muted);
        let place = UiBuilder::new()
            .max_rect(
                foot.with_min_x(foot.left() + 36.0)
                    .with_max_x(foot.right() - 12.0),
            )
            .layout(Layout::left_to_right(Align::Center));
        let about = if let Some(port) = session.listens {
            listening::waits(session, port).into()
        } else if session.abilities.pauses {
            t!("debug_panel.running.about")
        } else {
            t!("debug_panel.running.never_pauses")
        };
        let note = RichText::new(about)
            .font(FontId::proportional(text::SMALL))
            .color(pal().muted);
        ui.new_child(place).add(Label::new(note).truncate());
    }
    ui.allocate_rect(whole, Sense::hover());
}

#[cfg(test)]
mod tests;
