//! One question to the agent and what came of it: the steps that it took, the answer, and what
//! can be done next.

use crate::button::{ActionButton, IconButton, focus_ring_in, paint_spinner};
use crate::card::Card;
use crate::message::Message;
use crate::preview::{Around, Pressed};
use crate::section::{SectionHeader, chevron};
use crate::theme::{control, radius, row, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::ui::parts;
use crate::{AgentTurn, App, Context, RichText, Ui, agent, language, pal};
use agent::Step;
use egui::collapsing_header::CollapsingState;
use egui::{Align, Label, Layout, Rect, Role, Sense, Stroke, UiBuilder, WidgetInfo, pos2, vec2};
use egui_commonmark::CommonMarkCache;
use std::borrow::Cow;
use std::time::Duration;

/// Turns of a conversation drawn in full; earlier ones start collapsed.
const RECENT_TURNS: usize = 20;
/// The steps shown while the agent works: the latest ones.
const LATEST_STEPS: usize = 6;
/// The room that a question leaves at the left, so that it is not taken for an answer.
const BESIDE_QUESTION: f32 = 56.0;
/// The height of a step.
const STEP: f32 = 24.0;

/// What was pressed in a conversation.
enum Click {
    Answer(Pressed),
    /// Put the question into the message again.
    Again(String),
    /// Let the agent do this now.
    Do(String),
}

/// What a turn is drawn with.
struct Scene<'a> {
    cache: &'a mut CommonMarkCache,
    around: Around<'a>,
    /// The agent asked something and does not go on.
    waits: bool,
    /// More than one agent answers in this conversation, so each says its name.
    named: bool,
}

impl App {
    /// The turns of the current conversation, the older ones folded.
    pub(super) fn conversation(&mut self, ui: &mut Ui, ctx: &Context) {
        let session = self.agent_session;
        let insert = self
            .active
            .is_some_and(|index| self.tabs[index].editable() && self.tabs[index].large.is_none());
        let workspace = self.workspace.as_ref();
        let mut turns: Vec<_> = self
            .agent_turns
            .iter_mut()
            .filter(|turn| turn.session == session)
            .collect();
        let named = turns
            .windows(2)
            .any(|pair| pair[0].engine != pair[1].engine);
        let mut scene = Scene {
            cache: &mut self.markdown,
            around: Around {
                syntax: &self.syntax,
                theme: &self.themes.themes["base16-ocean.dark"],
                root: workspace.map(crate::Workspace::root),
                files: workspace.map_or(&[], |workspace| &workspace.files),
                insert,
            },
            waits: self.permission.is_some(),
            named,
        };
        let recent_from = turns.len().saturating_sub(RECENT_TURNS);
        let last = turns.len().saturating_sub(1);
        // While the agent works, or its changes wait, it takes no new request.
        let free = self.agent_job.is_none() && self.work_job.is_none() && self.work.is_none();
        let mut click = None;
        for (at, turn) in turns.iter_mut().enumerate() {
            let shown = if at < recent_from {
                // Older turns are only laid out when opened.
                let title = turn.prompt.lines().next().unwrap_or_default();
                let title: String = title.chars().take(90).collect();
                let older = ("older-turn", session, at);
                let header = SectionHeader::new(title);
                let open = |ui: &mut Ui| scene.turn(ui, turn, false);
                header.fold(ui, older, false, open).flatten()
            } else {
                let turn_ui = |ui: &mut Ui| scene.turn(ui, turn, free && at == last);
                ui.push_id(("turn", session, at), turn_ui).inner
            };
            click = click.or(shown);
        }
        match click {
            Some(Click::Answer(Pressed::Open(place))) => {
                let position = language::Position {
                    line: place.line.saturating_sub(1),
                    character: place.column.saturating_sub(1),
                };
                self.panels.maximized = false;
                self.open_at(&place.file, position);
            }
            Some(Click::Answer(Pressed::Insert(code))) => self.insert_at_caret(&code),
            Some(Click::Again(prompt)) => {
                self.prompt = prompt;
                ui.memory_mut(|memory| memory.request_focus(egui::Id::unique("agent-prompt")));
            }
            Some(Click::Do(request)) => self.ask_to_do(request, ctx),
            None => {}
        }
    }

    /// Sends a request in the mode that changes files. The mode in the message stays as it was.
    fn ask_to_do(&mut self, request: String, ctx: &Context) {
        let typed = std::mem::replace(&mut self.prompt, request);
        let mode = std::mem::replace(&mut self.agent_mode, agent::Mode::Execute);
        self.send_agent(ctx);
        if self.prompt.is_empty() {
            self.prompt = typed;
            self.agent_mode = mode;
        }
    }

    /// Puts code into the open file, where its caret is, and selects it.
    fn insert_at_caret(&mut self, code: &str) {
        let Some(tab) = self.active.map(|index| &mut self.tabs[index]) else {
            return;
        };
        let carets = tab.view.carets.list();
        tab.undo
            .checkpoint(&crate::undo::Snapshot::new(&tab.text, carets));
        let cursor = tab.view.cursor;
        let at = crate::byte_at(&tab.text, cursor);
        let code = whole_lines(&tab.text, at, code);
        tab.text.insert_str(at, &code);
        tab.changes += 1;
        tab.view.highlight = None;
        tab.queue_jump(cursor..cursor + code.chars().count());
        self.focus_editor = true;
    }
}

/// `code` as it goes into `text` at the byte `at`. In front of a line it gets a line of its own.
fn whole_lines<'a>(text: &str, at: usize, code: &'a str) -> Cow<'a, str> {
    let (before, after) = text.split_at(at);
    let before = before.rsplit('\n').next().unwrap_or_default();
    let after = after.lines().next().unwrap_or_default();
    if before.trim().is_empty() && !after.trim().is_empty() {
        Cow::Owned(format!("{code}\n{before}"))
    } else {
        Cow::Borrowed(code)
    }
}

impl Scene<'_> {
    /// One message and its answer. `latest` when it is the last one and the agent is free.
    fn turn(&mut self, ui: &mut Ui, turn: &mut AgentTurn, latest: bool) -> Option<Click> {
        // Descriptions of the changes are not something that a person asked for.
        if turn.purpose != agent::Purpose::Annotate {
            ui.add_space(4.0);
            question(ui, turn);
            ui.add_space(12.0);
        }
        if self.named {
            ui.label(RichText::new(turn.engine).strong());
            ui.add_space(4.0);
        }
        if !turn.steps.is_empty() {
            steps(ui, turn);
            ui.add_space(10.0);
        }
        let pressed = self.answer(ui, turn);
        if turn.result.is_none() {
            waiting(ui, self.waits, turn.steps.is_empty());
        }
        failure(ui, turn);
        let next = next_actions(ui, turn, latest);
        ui.add_space(16.0);
        pressed.map(Click::Answer).or(next)
    }

    fn answer(&mut self, ui: &mut Ui, turn: &mut AgentTurn) -> Option<Pressed> {
        let note = match (&turn.purpose, turn.result.is_none()) {
            (agent::Purpose::Annotate, true) => Some(t!("agent_panel.annotating")),
            (agent::Purpose::Annotate, false) => Some(t!("agent_panel.descriptions_in_review")),
            (agent::Purpose::Propose(_), true) => Some(t!("agent_panel.proposing")),
            // The proposal card below shows the result.
            (agent::Purpose::Propose(_), false) => return None,
            _ => None,
        };
        if let Some(note) = note {
            ui.label(RichText::new(note).color(pal().muted));
            return None;
        }
        let answer = turn.answer.trim();
        if answer.is_empty() {
            return None;
        }
        turn.shown.show(ui, self.cache, answer, &self.around)
    }
}

/// The question at the right, on the fill of what a person chose.
fn question(ui: &mut Ui, turn: &AgentTurn) {
    let padding = vec2(12.0, 8.0);
    let room = ui.available_width();
    let most = (room - BESIDE_QUESTION - 2.0 * padding.x).max(40.0);
    let font = egui::FontId::proportional(text::BODY);
    let ink = pal().ink;
    let laid = ui
        .painter()
        .layout(turn.prompt.clone(), font.clone(), ink, most);
    let size = (laid.size() + vec2(1.0, 0.0)).ceil();
    let (row, _) = ui.allocate_exact_size(vec2(room, size.y + 2.0 * padding.y), Sense::hover());
    let bubble = Rect::from_min_max(
        pos2(row.right() - size.x - 2.0 * padding.x, row.top()),
        row.max,
    );
    ui.painter()
        .rect_filled(bubble, radius::CONTROL, pal().active);
    let label = RichText::new(&turn.prompt).font(font).color(ink);
    let builder = UiBuilder::new().max_rect(bubble.shrink2(padding));
    // Not `put`, which would let the next widget begin inside the bubble.
    ui.new_child(builder)
        .add(Label::new(label).selectable(true).wrap());
    if turn.images > 0 {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let images = t!("agent_panel.images", n = turn.images);
            ui.label(RichText::new(images).size(text::SMALL).color(pal().muted));
        });
    }
}

fn waiting(ui: &mut Ui, waits: bool, alone: bool) {
    if !waits && !alone {
        return;
    }
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(control::ICON));
        if waits {
            ui.label(RichText::new(t!("agent_panel.waits")).color(pal().muted));
        }
    });
}

fn failure(ui: &mut Ui, turn: &AgentTurn) {
    let Some(status) = turn.result.as_ref().filter(|status| !status.success()) else {
        return;
    };
    ui.add_space(4.0);
    let message = if turn.answer.contains("Not logged in") {
        let help = if turn.engine == "Codex" {
            t!("agent_panel.codex_login")
        } else {
            t!("agent_panel.claude_login", engine = turn.engine)
        };
        Message::warning(help).title(status.to_string())
    } else {
        Message::warning(status.to_string())
    };
    message.show(ui);
}

/// What the answer cost, buttons to copy it and to ask again, and, below code in the latest
/// answer, to have it done.
fn next_actions(ui: &mut Ui, turn: &AgentTurn, latest: bool) -> Option<Click> {
    let done = turn.result.as_ref()?.success();
    let mut click = None;
    let asked = matches!(turn.purpose, agent::Purpose::Chat | agent::Purpose::Steps);
    let code = turn.purpose == agent::Purpose::Chat && turn.answer.contains("```");
    let usage = turn.usage.filter(|usage| usage.input + usage.output > 0);
    if !asked && usage.is_none() {
        return None;
    }
    ui.add_space(8.0);
    let row = vec2(ui.available_width(), control::TOOLBAR);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if asked {
            let again = IconButton::new(MenuIcon::Again, t!("agent_panel.ask_again")).row();
            let again = again.hint(t!("agent_panel.ask_again.tooltip"));
            if ui.add(again).clicked() {
                click = Some(Click::Again(turn.prompt.clone()));
            }
        }
        if asked && !turn.answer.is_empty() {
            let copy = IconButton::new(MenuIcon::Copy, t!("agent_panel.copy_answer")).row();
            if ui.add(copy).clicked() {
                ui.copy_text(turn.answer.trim().to_owned());
            }
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if latest && done && code {
                click = click.take().or(requests(ui));
            } else if let Some(usage) = usage {
                let label = RichText::new(usage.label()).size(text::CAPTION);
                ui.label(label.color(pal().muted)).on_hover_text(t!(
                    "agent_panel.tokens_in_out",
                    input = usage.input,
                    output = usage.output
                ));
            }
        });
    });
    click
}

/// Buttons that let the agent do what its answer describes.
fn requests(ui: &mut Ui) -> Option<Click> {
    let change = ActionButton::secondary(t!("agent_panel.make_change"));
    let change = ui
        .add(change.icon(MenuIcon::Pencil).toolbar())
        .on_hover_text(t!("agent_panel.make_change.tooltip"));
    let test = ActionButton::secondary(t!("agent_panel.write_test")).toolbar();
    let test = ui
        .add(test)
        .on_hover_text(t!("agent_panel.write_test.tooltip"));
    let request = if change.clicked() {
        t!("agent_panel.make_change.request")
    } else if test.clicked() {
        t!("agent_panel.write_test.request")
    } else {
        return None;
    };
    Some(Click::Do(request.into_owned()))
}

/// What the agent did so far. Only reading is one quiet line; changes and commands are a card
/// that shows them. While it works, the latest steps are there.
pub(super) fn steps(ui: &mut Ui, turn: &AgentTurn) {
    let running = turn.result.is_none();
    let quiet = !running && turn.steps.iter().all(|step| step.quiet);
    let id = ui.make_persistent_id(("steps", running));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, !quiet);
    let shown = if running {
        &turn.steps[turn.steps.len().saturating_sub(LATEST_STEPS)..]
    } else {
        &turn.steps[..]
    };
    let draw = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if steps_header(ui, turn, quiet, state.is_open()) {
            state.toggle(ui);
        }
        state.show_body_unindented(ui, |ui| {
            for (at, step) in shown.iter().enumerate() {
                step_line(ui, step, at > 0);
            }
            ui.add_space(4.0);
        });
    };
    if quiet {
        ui.scope(draw);
    } else {
        Card::new().dense().show(ui, draw);
    }
    state.store(ui.ctx());
}

/// The line above the steps; true when it was pressed.
fn steps_header(ui: &mut Ui, turn: &AgentTurn, quiet: bool, open: bool) -> bool {
    let size = vec2(ui.available_width(), row::DENSE);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let count = crate::i18n::plural("agent_panel.steps_count", turn.steps.len());
    let took = turn.took.map(duration);
    let (title, note) = if quiet {
        (count, took.unwrap_or_default())
    } else {
        let title = match &turn.result {
            None => t!("agent_panel.working"),
            Some(status) if status.success() => t!("agent_panel.done"),
            Some(_) => t!("agent_panel.stopped"),
        };
        let parts: Vec<String> = std::iter::once(count).chain(took).collect();
        (title.into_owned(), parts.join(" · "))
    };
    let spoken = format!("{title}, {note}");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(open));
    let y = rect.center().y;
    let ink = if response.hovered() || !quiet {
        pal().ink
    } else {
        pal().muted
    };
    let icon = pos2(rect.left() + 8.0, y);
    let mut left = rect.left() + 24.0;
    if quiet {
        ui.painter().add(chevron(icon, open, pal().muted));
    } else {
        match &turn.result {
            None => paint_spinner(ui, icon, pal().accent),
            Some(status) => {
                let (sign, color) = if status.success() {
                    (MenuIcon::CircleCheck, pal().green)
                } else {
                    (MenuIcon::CircleAlert, pal().amber)
                };
                let place = Rect::from_center_size(icon, vec2(control::ICON, control::ICON));
                menu_icons::paint(ui, place, sign, color);
            }
        }
        let arrow = pos2(rect.right() - 8.0, y);
        ui.painter().add(chevron(arrow, open, pal().muted));
    }
    let weight = if quiet { text::NORMAL } else { text::SEMIBOLD };
    let points = if quiet { text::SMALL } else { text::BODY };
    let format = text::weighted(points, weight, ink);
    let title = parts::text(ui, &title, format, rect.right() - left - 20.0);
    parts::paint_text(ui, &title, left, y);
    left += title.size().x + 8.0;
    let format = text::weighted(text::SMALL, text::NORMAL, pal().muted);
    let end = rect.right() - if quiet { 0.0 } else { 20.0 };
    let note = parts::text(ui, &note, format, (end - left).max(0.0));
    let left = if quiet { end - note.size().x } else { left };
    parts::paint_text(ui, &note, left, y);
    focus_ring_in(ui, &response, rect, radius::SMALL);
    response.clicked()
}

/// One step: what the agent did, to what, and what came of it.
fn step_line(ui: &mut Ui, step: &Step, joined: bool) {
    let size = vec2(ui.available_width(), STEP);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let spoken = step.to_string();
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let y = rect.center().y;
    let x = rect.left() + 8.0;
    if joined {
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().vline(x, y - STEP + 5.0..=y - 5.0, line);
    }
    let dot = if step.failed {
        pal().error
    } else {
        pal().green
    };
    ui.painter().circle_filled(pos2(x, y), 3.0, dot);
    let plain = |ink| text::weighted(text::SMALL, text::NORMAL, ink);
    let note = parts::text(ui, &step.note, plain(pal().muted), rect.width() / 2.0);
    let end = rect.right() - note.size().x;
    parts::paint_text(ui, &note, end, y);
    let mut left = rect.left() + 24.0;
    let verb = parts::text(ui, &step.verb, plain(pal().muted), end - left);
    parts::paint_text(ui, &verb, left, y);
    left += verb.size().x + 6.0;
    let code = egui::TextFormat::simple(egui::FontId::monospace(text::SMALL), pal().ink);
    let what = parts::text(ui, &step.what, code, (end - left - 8.0).max(0.0));
    parts::paint_text(ui, &what, left, y);
    let cut = what.elided;
    if cut {
        response.on_hover_text(spoken);
    }
}

/// How long it took, such as "48 s" or "2 min 5 s".
fn duration(took: Duration) -> String {
    let seconds = took.as_secs();
    if seconds < 60 {
        format!("{} s", seconds.max(1))
    } else {
        format!("{} min {} s", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_in_front_of_a_line_gets_its_own() {
        for (text, at, expected) in [
            ("a\nb", 2, "a\nx\nb"),
            ("a\n  b", 4, "a\n  x\n  b"),
            ("a\n", 2, "a\nx"),
            ("f()", 2, "f(x)"),
        ] {
            let mut changed = text.to_owned();
            changed.insert_str(at, &whole_lines(text, at, "x"));
            assert_eq!(changed, expected);
        }
    }

    #[test]
    fn a_duration_is_short() {
        for (seconds, expected) in [(0, "1 s"), (48, "48 s"), (125, "2 min 5 s")] {
            assert_eq!(duration(Duration::from_secs(seconds)), expected);
        }
    }
}
