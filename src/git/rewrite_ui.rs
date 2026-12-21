//! The questions the commit menu asks before it changes history, and the interactive rebase
//! dialog. The git commands themselves are in [`super::rewrite`].

use super::rewrite::{self, Impact, Job, Kind, Mode, Plan, Verb};
use super::{Action, App, Context, Key, RichText, Ui, pal};
use crate::history::CommitChoice;
use crate::ui::menu_icons::{self, MenuIcon};
use egui::{Color32, Margin, Rect, Sense, vec2};
use std::collections::HashMap;

/// What the commit menu is waiting for the person to answer.
pub(crate) enum Pending {
    Confirm(Confirm),
    Reword(Reword),
    Name(Name),
    Rebase(Box<Rebase>),
}

#[derive(Clone, Copy, PartialEq)]
enum Danger {
    Drop,
    Squash,
    Reset,
}

/// A rewrite that is shown with what it touches before it runs.
pub(crate) struct Confirm {
    danger: Danger,
    short: String,
    subject: String,
    job: Job,
    impact: Impact,
    branch: String,
}

pub(crate) struct Reword {
    hash: String,
    short: String,
    message: String,
    original: String,
    impact: Impact,
}

pub(crate) struct Name {
    hash: String,
    short: String,
    tag: bool,
    text: String,
}

/// The interactive rebase dialog.
pub(crate) struct Rebase {
    plan: Plan,
    branch: String,
    onto: String,
    selected: usize,
    /// Every highlighted row, `selected` included: verbs apply to all of them.
    picked: std::collections::BTreeSet<usize>,
    /// The full message of each commit, by hash.
    bodies: HashMap<String, String>,
    /// What the person typed for a commit's group, by the hash of the group's first commit.
    edits: HashMap<String, String>,
    combine: bool,
    keep_author: bool,
    /// The message field has the keyboard, so letters are text and not verbs.
    typing: bool,
    /// The row whose handle is being dragged.
    dragging: Option<usize>,
}

fn short(hash: &str) -> String {
    hash.get(..7).unwrap_or(hash).to_owned()
}

impl App {
    fn git_root(&self) -> Option<std::path::PathBuf> {
        self.workspace.as_ref().map(|w| w.root().to_path_buf())
    }

    fn rewrite_failed(&mut self, error: &str) {
        self.status = format!("Git: {error}");
        self.git.error = Some(error.to_owned());
    }

    /// The person picked a rewriting entry of a commit's menu.
    pub(crate) fn start_rewrite(&mut self, hash: &str, choice: CommitChoice, ctx: &Context) {
        let Some(root) = self.git_root() else {
            return;
        };
        let job = match choice {
            CommitChoice::CherryPick => Job::CherryPick(hash.to_owned()),
            CommitChoice::Revert => Job::Revert(hash.to_owned()),
            CommitChoice::Reset(Mode::Hard) => {
                return self.ask_reset(&root, hash);
            }
            CommitChoice::Reset(mode) => Job::Reset {
                hash: hash.to_owned(),
                mode,
            },
            CommitChoice::Drop => return self.ask_plan(&root, hash, Danger::Drop),
            CommitChoice::Squash => return self.ask_plan(&root, hash, Danger::Squash),
            CommitChoice::Reword => return self.ask_reword(&root, hash),
            CommitChoice::Rebase => {
                // The list takes Alt+↑/↓ and letters, which a focused editor would take first.
                ctx.memory_mut(|memory| {
                    if let Some(id) = memory.focused() {
                        memory.surrender_focus(id);
                    }
                });
                return self.ask_rebase(&root, hash);
            }
            CommitChoice::Branch | CommitChoice::Tag => {
                self.git.rewrite = Some(Pending::Name(Name {
                    hash: hash.to_owned(),
                    short: short(hash),
                    tag: choice == CommitChoice::Tag,
                    text: String::new(),
                }));
                return;
            }
            _ => return,
        };
        self.run_rewrite(job, ctx);
    }

    /// Start the job, or hold it until the git command that is running has finished.
    fn run_rewrite(&mut self, job: Job, ctx: &Context) {
        self.git.error = None;
        if self.git.busy() {
            self.git.rewrite_queue = Some(job);
            ctx.request_repaint();
        } else {
            self.run_git(Action::Rewrite(job), ctx);
        }
    }

    fn current_branch(&self) -> String {
        self.workspace
            .as_ref()
            .and_then(|workspace| workspace.branch.clone())
            .unwrap_or_else(|| "HEAD".to_owned())
    }

    fn subject_of(&self, hash: &str) -> String {
        self.git
            .history
            .iter()
            .find(|row| row.commit.hash == hash)
            .map_or_default(|row| row.commit.subject.clone())
    }

    fn ask_reset(&mut self, root: &std::path::Path, hash: &str) {
        self.git.rewrite = Some(Pending::Confirm(Confirm {
            danger: Danger::Reset,
            short: short(hash),
            subject: self.subject_of(hash),
            job: Job::Reset {
                hash: hash.to_owned(),
                mode: Mode::Hard,
            },
            impact: rewrite::impact_of_reset(root, hash),
            branch: self.current_branch(),
        }));
    }

    fn ask_plan(&mut self, root: &std::path::Path, hash: &str, danger: Danger) {
        let plan = if danger == Danger::Drop {
            rewrite::plan_drop(root, hash)
        } else {
            rewrite::plan_squash(root, hash)
        };
        match plan {
            Ok(plan) => {
                self.git.rewrite = Some(Pending::Confirm(Confirm {
                    danger,
                    short: short(hash),
                    subject: self.subject_of(hash),
                    job: Job::Rebase(Plan {
                        backup: true,
                        autostash: true,
                        ..plan
                    }),
                    impact: rewrite::impact_of_rewrite(root, hash),
                    branch: self.current_branch(),
                }));
            }
            Err(error) => self.rewrite_failed(&error),
        }
    }

    fn ask_reword(&mut self, root: &std::path::Path, hash: &str) {
        let mut command = super::git(root);
        command.args(["log", "-1", "--format=%B", hash]);
        match super::run(command, &[]) {
            Ok(out) => {
                let message = String::from_utf8_lossy(&out).trim().to_owned();
                self.git.rewrite = Some(Pending::Reword(Reword {
                    hash: hash.to_owned(),
                    short: short(hash),
                    original: message.clone(),
                    message,
                    impact: rewrite::impact_of_rewrite(root, hash),
                }));
            }
            Err(error) => self.rewrite_failed(&error),
        }
    }

    fn ask_rebase(&mut self, root: &std::path::Path, hash: &str) {
        let plan = match rewrite::plan_from(root, hash) {
            Ok(plan) => plan,
            Err(error) => return self.rewrite_failed(&error),
        };
        let bodies = rewrite::full_messages(root, plan.base.as_deref());
        self.git.rewrite = Some(Pending::Rebase(Box::new(Rebase {
            onto: rewrite::onto_name(root, plan.base.as_deref()),
            branch: self.current_branch(),
            plan: Plan {
                backup: true,
                autostash: true,
                ..plan
            },
            selected: 0,
            picked: std::collections::BTreeSet::from([0]),
            bodies,
            edits: HashMap::new(),
            combine: true,
            keep_author: false,
            typing: false,
            dragging: None,
        })));
    }

    /// Say what a finished job did, and drop what the old hashes pointed at.
    pub(super) fn rewrite_done(&mut self, kind: Kind) {
        let stopped = self
            .git
            .status
            .as_ref()
            .is_some_and(|status| status.operation.is_some());
        self.status = match kind {
            _ if stopped => t!("git.rewrite.done.stopped"),
            Kind::CherryPick => t!("git.rewrite.done.cherry_pick"),
            Kind::Revert => t!("git.rewrite.done.revert"),
            Kind::Reset => t!("git.rewrite.done.reset"),
            Kind::Branch => t!("git.rewrite.done.branch"),
            Kind::Tag => t!("git.rewrite.done.tag"),
            Kind::Rebase => t!("git.rewrite.done.rebase"),
        }
        .into_owned();
        self.reload_open_tabs();
        if matches!(kind, Kind::Reset | Kind::Rebase) {
            self.git.history_selected = None;
            self.git.history_detail = None;
        }
    }

    /// Draw whichever question is open.
    pub(crate) fn rewrite_window(&mut self, ctx: &Context) {
        if self.git.rewrite_queue.is_some() && !self.git.busy() {
            if let Some(job) = self.git.rewrite_queue.take() {
                self.run_git(Action::Rewrite(job), ctx);
            }
        } else if self.git.rewrite_queue.is_some() {
            ctx.request_repaint();
        }
        let Some(pending) = self.git.rewrite.take() else {
            return;
        };
        let (keep, job) = match pending {
            Pending::Confirm(confirm) => confirm_window(ctx, confirm),
            Pending::Reword(reword) => reword_window(ctx, reword, self.git_root()),
            Pending::Name(name) => name_window(ctx, name),
            Pending::Rebase(dialog) => rebase_window(ctx, *dialog),
        };
        self.git.rewrite = keep;
        if let Some(job) = job {
            self.run_rewrite(job, ctx);
        }
    }
}

type Answer = (Option<Pending>, Option<Job>);

fn dialog_frame(ctx: &Context) -> egui::Frame {
    egui::Frame::new()
        .fill(pal().card)
        .stroke(egui::Stroke::new(1.0, pal().line))
        .corner_radius(12)
        .inner_margin(Margin::same(18))
        .shadow(ctx.global_style().visuals.window_shadow)
}

pub(super) fn dialog(ctx: &Context, id: &'static str) -> egui::Window<'static> {
    egui::Window::new(id)
        .id(egui::Id::unique(id))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .frame(dialog_frame(ctx))
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
}

/// How much history a rewrite touches, and whether it was already pushed.
fn impact_lines(ui: &mut Ui, impact: &Impact, noun: &str) {
    ui.label(
        RichText::new(t!(
            "git.rewrite.impact",
            what = crate::i18n::plural("git.rewrite.commits", impact.commits),
            noun = noun
        ))
        .color(pal().ink),
    );
    if impact.pushed > 0 {
        let remote = impact.remote.clone().unwrap_or_else(|| "origin".to_owned());
        warning(
            ui,
            &t!(
                "git.rewrite.pushed",
                what = crate::i18n::plural("git.rewrite.commits", impact.pushed),
                remote = remote
            ),
        );
    } else {
        ui.label(RichText::new(t!("git.rewrite.not_pushed")).color(pal().muted));
    }
}

fn warning(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
        menu_icons::paint(
            ui,
            Rect::from_center_size(rect.center(), vec2(14.0, 14.0)),
            MenuIcon::CircleAlert,
            pal().amber,
        );
        ui.add(egui::Label::new(RichText::new(text).color(pal().amber)).wrap());
    });
}

pub(super) fn buttons(ui: &mut Ui, label: &str, danger: bool, ready: bool) -> Option<bool> {
    let mut answer = None;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let text = if danger {
            RichText::new(label).color(pal().error)
        } else {
            RichText::new(label)
        };
        let button = egui::Button::new(text);
        let clicked = if danger {
            ui.add_enabled(ready, button).clicked()
        } else {
            ui.add_enabled(ready, crate::theme::primary(button))
                .clicked()
        };
        if clicked {
            answer = Some(true);
        }
        if ui.button(t!("common.cancel")).clicked() {
            answer = Some(false);
        }
    });
    answer
}

fn confirm_window(ctx: &Context, confirm: Confirm) -> Answer {
    let (title, body, button, noun) = match confirm.danger {
        Danger::Drop => (
            t!("git.rewrite.drop.title"),
            t!("git.rewrite.drop.body"),
            t!("git.rewrite.drop.confirm"),
            t!("git.rewrite.noun.rewritten"),
        ),
        Danger::Squash => (
            t!("git.rewrite.squash.title"),
            t!("git.rewrite.squash.body"),
            t!("git.rewrite.squash.confirm"),
            t!("git.rewrite.noun.rewritten"),
        ),
        Danger::Reset => (
            t!("git.rewrite.reset.title"),
            t!("git.rewrite.reset.body", branch = confirm.branch),
            t!("git.rewrite.reset.confirm"),
            t!("git.rewrite.noun.leave"),
        ),
    };
    let mut answer = None;
    dialog(ctx, "git-rewrite-confirm").show(ctx, |ui| {
        ui.set_width(430.0);
        ui.label(RichText::new(title).size(15.0).strong().color(pal().ink));
        ui.label(
            RichText::new(format!("{}  {}", confirm.short, confirm.subject))
                .monospace()
                .size(11.5)
                .color(pal().muted),
        );
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(body).color(pal().ink)).wrap());
        ui.add_space(6.0);
        impact_lines(ui, &confirm.impact, &noun);
        if confirm.danger == Danger::Reset && confirm.impact.dirty > 0 {
            warning(
                ui,
                &t!("git.rewrite.reset.dirty", count = confirm.impact.dirty),
            );
        }
        if confirm.danger != Danger::Reset {
            ui.add_space(4.0);
            ui.label(RichText::new(t!("git.rewrite.backup_note")).color(pal().muted));
        }
        answer = buttons(ui, &button, true, true);
    });
    match answer {
        Some(true) => (None, Some(confirm.job)),
        Some(false) => (None, None),
        None => (Some(Pending::Confirm(confirm)), None),
    }
}

fn reword_window(ctx: &Context, mut reword: Reword, root: Option<std::path::PathBuf>) -> Answer {
    let mut answer = None;
    let ready = !rewrite::clean_message(&reword.message).is_empty();
    dialog(ctx, "git-rewrite-reword").show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(
            RichText::new(t!("git.rewrite.reword.title"))
                .size(15.0)
                .strong()
                .color(pal().ink),
        );
        ui.label(
            RichText::new(reword.short.clone())
                .monospace()
                .size(11.5)
                .color(pal().muted),
        );
        ui.add_space(8.0);
        let edit = ui.add(
            crate::theme::textarea(&mut reword.message)
                .desired_width(f32::INFINITY)
                .desired_rows(5),
        );
        edit.request_focus();
        ui.add_space(6.0);
        impact_lines(ui, &reword.impact, &t!("git.rewrite.noun.rewritten"));
        answer = buttons(ui, &t!("git.rewrite.reword.confirm"), false, ready);
    });
    match answer {
        Some(true) => {
            let plan = root
                .ok_or_else(String::new)
                .and_then(|root| rewrite::plan_reword(&root, &reword.hash, &reword.message));
            let changed = reword.message.trim() != reword.original.trim();
            match plan {
                Ok(plan) if changed => (
                    None,
                    Some(Job::Rebase(Plan {
                        backup: false,
                        autostash: true,
                        ..plan
                    })),
                ),
                _ => (None, None),
            }
        }
        Some(false) => (None, None),
        None => (Some(Pending::Reword(reword)), None),
    }
}

fn name_window(ctx: &Context, mut named: Name) -> Answer {
    let mut answer = None;
    let ready = !named.text.trim().is_empty();
    let title = if named.tag {
        t!("git.rewrite.tag.title")
    } else {
        t!("git.rewrite.branch.title")
    };
    dialog(ctx, "git-rewrite-name").show(ctx, |ui| {
        ui.set_width(340.0);
        ui.label(RichText::new(title).size(15.0).strong().color(pal().ink));
        ui.label(
            RichText::new(named.short.clone())
                .monospace()
                .size(11.5)
                .color(pal().muted),
        );
        ui.add_space(8.0);
        let input = ui.add(
            crate::theme::input(&mut named.text)
                .hint_text(t!("git.rewrite.name_hint"))
                .desired_width(f32::INFINITY),
        );
        let enter = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if !enter {
            input.request_focus();
        }
        let create = buttons(ui, &t!("git.rewrite.create"), false, ready);
        answer = create.or((ready && enter).then_some(true));
    });
    match answer {
        Some(true) => {
            let name = named.text.trim().to_owned();
            let hash = named.hash;
            let job = if named.tag {
                Job::Tag { hash, name }
            } else {
                Job::Branch { hash, name }
            };
            (None, Some(job))
        }
        Some(false) => (None, None),
        None => (Some(Pending::Name(named)), None),
    }
}

// --- The interactive rebase dialog -------------------------------------------------------------

const REBASE_WIDTH: f32 = 880.0;
const LIST_WIDTH: f32 = 540.0;
const PANES: f32 = 440.0;

fn verb_tint(verb: Verb) -> Color32 {
    match verb {
        Verb::Pick => pal().muted,
        Verb::Reword => pal().blue,
        Verb::Squash | Verb::Fixup => pal().purple,
        Verb::Drop => pal().error,
    }
}

fn verb_icon(verb: Verb) -> MenuIcon {
    match verb {
        Verb::Pick => MenuIcon::Check,
        Verb::Reword => MenuIcon::Pencil,
        Verb::Squash | Verb::Fixup => MenuIcon::Squash,
        Verb::Drop => MenuIcon::Trash,
    }
}

impl Rebase {
    /// The index of the commit a group of squashes ends up in.
    fn head_of(&self, index: usize) -> Option<usize> {
        (0..=index)
            .rev()
            .find(|at| matches!(self.plan.steps[*at].verb, Verb::Pick | Verb::Reword))
    }

    /// Whether the commit at `index` is the head of a group that keeps a message of its own.
    fn group_message(&self, head: usize) -> Option<&'static str> {
        let step = &self.plan.steps[head];
        let joined = self.plan.steps[head + 1..]
            .iter()
            .take_while(|step| step.verb.joins() || step.verb == Verb::Drop)
            .any(|step| step.verb == Verb::Squash);
        if joined {
            Some("squash")
        } else if step.verb == Verb::Reword {
            Some("reword")
        } else {
            None
        }
    }

    fn original(&self, hash: &str) -> String {
        self.bodies
            .get(hash)
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    /// The text a group starts with: the first commit's message, then the messages of the
    /// commits that are squashed into it when they are combined.
    fn default_message(&self, head: usize) -> String {
        let first = &self.plan.steps[head];
        let mut text = self.original(&first.hash);
        if self.group_message(head) != Some("squash") {
            return text;
        }
        let members = self.plan.steps[head + 1..]
            .iter()
            .take_while(|step| step.verb.joins() || step.verb == Verb::Drop)
            .filter(|step| step.verb == Verb::Squash);
        let mut notes = format!("# {}: {}\n", short(&first.hash), first.subject);
        for step in members {
            if self.combine {
                text.push_str("\n\n");
                text.push_str(&self.original(&step.hash));
            }
            notes.push_str(&format!("# {}: {}\n", short(&step.hash), step.subject));
        }
        format!("{text}\n\n{notes}")
    }

    /// Where the messages the person edited, or the combined ones, go into the plan.
    fn finished(&self) -> Plan {
        let mut plan = self.plan.clone();
        for head in 0..plan.steps.len() {
            if !matches!(plan.steps[head].verb, Verb::Pick | Verb::Reword) {
                continue;
            }
            let hash = plan.steps[head].hash.clone();
            let Some(kind) = self.group_message(head) else {
                continue;
            };
            let text = self
                .edits
                .get(&hash)
                .cloned()
                .unwrap_or_else(|| self.default_message(head));
            if kind == "reword"
                && rewrite::clean_message(&text) == rewrite::clean_message(&self.original(&hash))
            {
                plan.steps[head].verb = Verb::Pick;
                continue;
            }
            plan.messages.insert(hash, text);
        }
        for step in &mut plan.steps {
            if step.verb == Verb::Reword {
                step.verb = Verb::Pick;
            }
        }
        plan.reset_author = !self.keep_author;
        plan
    }

    /// Commits from the first change on are replayed, so a pushed one among them is rewritten.
    fn pushed(&self) -> usize {
        let first = self
            .plan
            .steps
            .iter()
            .position(|step| step.verb != Verb::Pick);
        first.map_or(0, |first| {
            self.plan.steps[first..]
                .iter()
                .filter(|step| step.pushed)
                .count()
        })
    }

    /// Give every highlighted commit the verb.
    fn set_verb(&mut self, verb: Verb) {
        for index in &self.picked {
            if let Some(step) = self.plan.steps.get_mut(*index) {
                step.verb = verb;
            }
        }
    }

    /// A click on a row: Shift extends from the last one clicked, Ctrl or Cmd adds or removes
    /// the row, a plain click picks only it.
    fn click(&mut self, index: usize, modifiers: egui::Modifiers) {
        if modifiers.shift {
            let (from, to) = (self.selected.min(index), self.selected.max(index));
            self.picked.extend(from..=to);
        } else if modifiers.command {
            if !self.picked.remove(&index) {
                self.picked.insert(index);
            }
            if self.picked.is_empty() {
                self.picked.insert(index);
            }
        } else {
            self.picked = std::collections::BTreeSet::from([index]);
        }
        self.selected = index;
    }

    fn move_selected(&mut self, down: bool) {
        if self.picked.len() > 1 {
            return;
        }
        let at = self.selected;
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if to < self.plan.steps.len() {
            self.plan.steps.swap(at, to);
            self.selected = to;
            self.picked = std::collections::BTreeSet::from([to]);
        }
    }

    /// Take the commit at `from` out and put it into the slot before row `slot` (counted
    /// before the commit leaves), so `slot == len` drops it at the end.
    fn move_to(&mut self, from: usize, slot: usize) {
        let to = if slot > from { slot - 1 } else { slot };
        if from >= self.plan.steps.len() || to >= self.plan.steps.len() || to == from {
            return;
        }
        let step = self.plan.steps.remove(from);
        self.plan.steps.insert(to, step);
        self.selected = to;
        self.picked = std::collections::BTreeSet::from([to]);
    }

    fn keys(&mut self, ctx: &Context) {
        // The modifiers of the key event itself, so a quick Alt+↓ that is released within the
        // same frame still counts.
        let presses = |key: Key, alt: bool| {
            ctx.input(|input| {
                input
                    .events
                    .iter()
                    .filter(|event| {
                        matches!(event, egui::Event::Key { key: pressed, pressed: true, modifiers, .. }
                            if *pressed == key && modifiers.alt == alt && !modifiers.command)
                    })
                    .count()
            })
        };
        let (up, down) = (presses(Key::ArrowUp, true), presses(Key::ArrowDown, true));
        let verb = [
            (Key::P, Verb::Pick),
            (Key::R, Verb::Reword),
            (Key::S, Verb::Squash),
            (Key::F, Verb::Fixup),
            (Key::D, Verb::Drop),
        ]
        .into_iter()
        .find(|(key, _)| presses(*key, false) > 0)
        .map(|(_, verb)| verb);
        if self.typing {
            return;
        }
        for _ in 0..up {
            self.move_selected(false);
        }
        for _ in 0..down {
            self.move_selected(true);
        }
        if let Some(verb) = verb {
            self.set_verb(verb);
        }
    }
}

fn rebase_window(ctx: &Context, mut dialog_state: Rebase) -> Answer {
    dialog_state.keys(ctx);
    let mut answer = None;
    let frame = dialog_frame(ctx).inner_margin(Margin::ZERO);
    egui::Window::new("git-rebase")
        .id(egui::Id::unique("git-rebase-dialog"))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .frame(frame)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(REBASE_WIDTH);
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            if rebase_header(ui, &dialog_state) {
                answer = Some(false);
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let top_down = egui::Layout::top_down(egui::Align::Min);
                ui.allocate_ui_with_layout(vec2(LIST_WIDTH, PANES), top_down, |ui| {
                    ui.set_min_size(vec2(LIST_WIDTH, PANES));
                    rebase_list(ui, &mut dialog_state);
                });
                ui.allocate_ui_with_layout(
                    vec2(REBASE_WIDTH - LIST_WIDTH, PANES),
                    top_down,
                    |ui| {
                        ui.set_min_size(vec2(REBASE_WIDTH - LIST_WIDTH, PANES));
                        rebase_message(ui, &mut dialog_state);
                    },
                );
            });
            if let Some(start) = rebase_footer(ui, &mut dialog_state) {
                answer = Some(start);
            }
        });
    match answer {
        Some(true) => (None, Some(Job::Rebase(dialog_state.finished()))),
        Some(false) => (None, None),
        None => (Some(Pending::Rebase(Box::new(dialog_state))), None),
    }
}

fn rebase_header(ui: &mut Ui, state: &Rebase) -> bool {
    let mut close = false;
    egui::Frame::new()
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(REBASE_WIDTH - 36.0);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                ui.painter()
                    .rect_filled(rect, 8.0, pal().accent.gamma_multiply(0.22));
                menu_icons::paint(
                    ui,
                    Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
                    MenuIcon::GitRebase,
                    pal().accent,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new(t!("git.rewrite.rebase.title"))
                            .size(16.0)
                            .strong()
                            .color(pal().ink),
                    );
                    let onto = if state.onto.is_empty() {
                        t!("git.rewrite.rebase.root").into_owned()
                    } else {
                        t!("git.rewrite.rebase.onto", onto = state.onto).into_owned()
                    };
                    ui.label(
                        RichText::new(format!(
                            "{} {} · {}",
                            state.branch,
                            onto,
                            crate::i18n::plural("git.rewrite.commits", state.plan.steps.len())
                        ))
                        .color(pal().muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, "Close")
                    });
                    let ink = if response.hovered() {
                        pal().ink
                    } else {
                        pal().muted
                    };
                    menu_icons::paint(
                        ui,
                        Rect::from_center_size(rect.center(), vec2(14.0, 14.0)),
                        MenuIcon::X,
                        ink,
                    );
                    close = response.clicked();
                });
            });
        });
    ui.painter().hline(
        ui.min_rect().x_range(),
        ui.min_rect().bottom(),
        egui::Stroke::new(1.0, pal().line),
    );
    close || ui.input(|input| input.key_pressed(Key::Escape))
}

fn rebase_list(ui: &mut Ui, state: &mut Rebase) {
    let header = egui::Frame::new()
        .fill(pal().base)
        .inner_margin(Margin::symmetric(24, 8));
    header.show(ui, |ui| {
        ui.set_width(LIST_WIDTH - 48.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(t!("git.rewrite.rebase.action").to_uppercase())
                    .size(11.0)
                    .strong()
                    .color(pal().muted),
            );
            ui.add_space(96.0);
            ui.label(
                RichText::new(t!("git.rewrite.rebase.commits").to_uppercase())
                    .size(11.0)
                    .strong()
                    .color(pal().muted),
            );
        });
    });
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.style_mut().interaction.selectable_labels = false;
    let mut clicked = None;
    let mut changed = Vec::new();
    let mut drag_from = None;
    let mut rows: Vec<Rect> = Vec::new();
    for (index, step) in state.plan.steps.iter().enumerate() {
        let selected = state.picked.contains(&index);
        let dropped = step.verb == Verb::Drop;
        let row = egui::Frame::new()
            .fill(match (selected, dropped) {
                (true, _) => pal().accent.gamma_multiply(0.22),
                (false, true) => pal().error.gamma_multiply(0.08),
                (false, false) => Color32::TRANSPARENT,
            })
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(LIST_WIDTH - 24.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let handle = ui
                        .add(
                            egui::Label::new(RichText::new("⠿").color(pal().muted))
                                .sense(Sense::drag()),
                        )
                        .on_hover_cursor(egui::CursorIcon::Grab);
                    if handle.drag_started() {
                        drag_from = Some(index);
                    }
                    if let Some(verb) = verb_picker(ui, index, step.verb) {
                        changed.push((index, verb));
                    }
                    let hash = RichText::new(short(&step.hash)).monospace();
                    ui.label(if dropped {
                        hash.strikethrough().color(pal().error.gamma_multiply(0.7))
                    } else {
                        hash.color(pal().accent)
                    });
                    if step.verb.joins() {
                        ui.label(RichText::new("↳").color(pal().muted));
                    }
                    let subject = RichText::new(&step.subject);
                    let subject = if dropped {
                        subject.strikethrough().color(pal().muted)
                    } else {
                        subject.color(pal().ink)
                    };
                    ui.add(egui::Label::new(subject).truncate());
                    if step.pushed {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            response.on_hover_text(t!("git.rewrite.rebase.pushed_tip"));
                            menu_icons::paint(ui, rect, MenuIcon::Cloud, pal().amber);
                        });
                    }
                });
            });
        rows.push(row.response.rect);
        if ui
            .interact(
                row.response.rect,
                ui.scope_id().with(("step", index)),
                Sense::click(),
            )
            .clicked()
        {
            clicked = Some(index);
        }
    }
    drag_rows(ui, state, drag_from, &rows);
    for (index, verb) in changed {
        // A verb picked on a highlighted row goes to every highlighted row.
        if !state.picked.contains(&index) {
            state.click(index, egui::Modifiers::NONE);
        }
        state.set_verb(verb);
        state.selected = index;
    }
    if let Some(index) = clicked {
        let modifiers = ui.input(|input| input.modifiers);
        state.click(index, modifiers);
    }
    ui.add_space(12.0);
    rebase_hints(ui);
}

/// Dragging a row by its handle: a line shows where it would land, and letting go moves it.
fn drag_rows(ui: &mut Ui, state: &mut Rebase, started: Option<usize>, rows: &[Rect]) {
    if let Some(index) = started {
        state.dragging = Some(index);
        state.click(index, egui::Modifiers::NONE);
    }
    let Some(from) = state.dragging else {
        return;
    };
    let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) else {
        state.dragging = None;
        return;
    };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let slot = rows
        .iter()
        .filter(|rect| rect.center().y < pointer.y)
        .count();
    if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
        let y = rows.get(slot).map_or(last.bottom(), Rect::top);
        ui.painter()
            .hline(first.x_range(), y, egui::Stroke::new(2.0, pal().accent));
    }
    if ui.input(|input| input.pointer.any_released()) {
        state.dragging = None;
        state.move_to(from, slot);
    }
}

fn verb_picker(ui: &mut Ui, index: usize, current: Verb) -> Option<Verb> {
    let mut chosen = None;
    let tint = verb_tint(current);
    let shown = ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, tint);
        ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::new(1.0, tint);
        ui.visuals_mut().widgets.open.bg_stroke = egui::Stroke::new(1.0, tint);
        egui::ComboBox::from_id_salt(("rebase-verb", index))
            .width(86.0)
            .selected_text(RichText::new(format!("\u{2003}  {}", current.word())).color(tint))
            .show_ui(ui, |ui| {
                for verb in Verb::ALL {
                    if ui
                        .selectable_label(
                            verb == current,
                            RichText::new(verb.word()).color(verb_tint(verb)),
                        )
                        .clicked()
                    {
                        chosen = Some(verb);
                    }
                }
            })
            .response
    });
    let rect = shown.inner.rect;
    menu_icons::paint(
        ui,
        Rect::from_center_size(
            egui::pos2(rect.left() + 17.0, rect.center().y),
            vec2(14.0, 14.0),
        ),
        verb_icon(current),
        tint,
    );
    chosen
}

fn rebase_hints(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.label(RichText::new(t!("git.rewrite.rebase.hint.select")).color(pal().muted));
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        ui.add_space(6.0);
        for key in [
            t!("git.rewrite.rebase.hint.move"),
            t!("git.rewrite.rebase.hint.pick"),
            t!("git.rewrite.rebase.hint.reword"),
            t!("git.rewrite.rebase.hint.squash"),
            t!("git.rewrite.rebase.hint.fixup"),
            t!("git.rewrite.rebase.hint.drop"),
        ] {
            ui.label(RichText::new(key).color(pal().muted));
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        menu_icons::paint(ui, rect, MenuIcon::Cloud, pal().amber);
        ui.label(RichText::new(t!("git.rewrite.rebase.pushed_tip")).color(pal().muted));
    });
}

fn rebase_message(ui: &mut Ui, state: &mut Rebase) {
    egui::Frame::new()
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(REBASE_WIDTH - LIST_WIDTH - 36.0);
            let head = state.head_of(state.selected);
            let kind = head.and_then(|head| state.group_message(head));
            let (Some(head), Some(kind)) = (head, kind) else {
                state.typing = false;
                ui.add(
                    egui::Label::new(
                        RichText::new(t!("git.rewrite.rebase.no_message")).color(pal().muted),
                    )
                    .wrap(),
                );
                return;
            };
            let hash = state.plan.steps[head].hash.clone();
            let (title, hint) = if kind == "squash" {
                let members: Vec<String> = std::iter::once(head)
                    .chain((head + 1..state.plan.steps.len()).take_while(|at| {
                        state.plan.steps[*at].verb.joins()
                            || state.plan.steps[*at].verb == Verb::Drop
                    }))
                    .filter(|at| state.plan.steps[*at].verb != Verb::Drop)
                    .map(|at| short(&state.plan.steps[at].hash))
                    .collect();
                (
                    t!("git.rewrite.rebase.squashed"),
                    t!(
                        "git.rewrite.rebase.squashed_hint",
                        list = members.join(" + ")
                    ),
                )
            } else {
                (
                    t!("git.rewrite.rebase.reworded"),
                    t!("git.rewrite.rebase.reworded_hint"),
                )
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                menu_icons::paint(
                    ui,
                    rect,
                    if kind == "squash" {
                        MenuIcon::Squash
                    } else {
                        MenuIcon::Pencil
                    },
                    pal().purple,
                );
                ui.label(RichText::new(title).strong().size(14.0).color(pal().ink));
            });
            ui.add(egui::Label::new(RichText::new(hint).color(pal().muted)).wrap());
            let default = state.default_message(head);
            let text = state.edits.entry(hash).or_insert(default);
            let field = ui.add(
                crate::theme::textarea(text)
                    .desired_width(f32::INFINITY)
                    .desired_rows(9),
            );
            state.typing = field.has_focus();
            ui.add_space(6.0);
            if kind == "squash" {
                let before = state.combine;
                ui.checkbox(&mut state.combine, t!("git.rewrite.rebase.combine"));
                if before != state.combine {
                    state.edits.clear();
                }
                ui.checkbox(&mut state.keep_author, t!("git.rewrite.rebase.keep_author"));
            }
        });
}

/// The warning and the buttons under the dialog. Returns `Some(true)` to start the rebase.
fn rebase_footer(ui: &mut Ui, state: &mut Rebase) -> Option<bool> {
    let pushed = state.pushed();
    let mut answer = None;
    let (fill, text) = if pushed > 0 {
        (
            pal().amber.gamma_multiply(0.16),
            t!(
                "git.rewrite.rebase.pushed_warning",
                what = crate::i18n::plural("git.rewrite.commits_is", pushed)
            ),
        )
    } else {
        (Color32::TRANSPARENT, t!("git.rewrite.rebase.rewrites"))
    };
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(18, 10))
        .show(ui, |ui| {
            ui.set_width(REBASE_WIDTH - 36.0);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                let ink = if pushed > 0 { pal().amber } else { pal().muted };
                menu_icons::paint(ui, rect, MenuIcon::CircleAlert, ink);
                ui.label(RichText::new(text).color(ink));
            });
        });
    egui::Frame::new()
        .inner_margin(Margin::symmetric(18, 12))
        .show(ui, |ui| {
            ui.set_width(REBASE_WIDTH - 36.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                ui.checkbox(&mut state.plan.backup, t!("git.rewrite.rebase.backup"));
                ui.checkbox(
                    &mut state.plan.autostash,
                    t!("git.rewrite.rebase.autostash"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = state.plan.steps.iter().any(|step| step.verb != Verb::Drop);
                    if ui
                        .add_enabled(
                            ready,
                            crate::theme::primary(egui::Button::new(t!(
                                "git.rewrite.rebase.start"
                            ))),
                        )
                        .clicked()
                    {
                        answer = Some(true);
                    }
                    if ui.button(t!("common.cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
        });
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::rewrite::Step;

    fn dialog(count: usize) -> Rebase {
        let steps = (0..count)
            .map(|at| Step {
                hash: format!("{at:040}"),
                subject: format!("commit {at}"),
                verb: Verb::Pick,
                pushed: false,
            })
            .collect();
        Rebase {
            plan: Plan {
                steps,
                ..Plan::default()
            },
            branch: "main".to_owned(),
            onto: String::new(),
            selected: 0,
            picked: std::collections::BTreeSet::from([0]),
            bodies: HashMap::new(),
            edits: HashMap::new(),
            combine: true,
            keep_author: false,
            typing: false,
            dragging: None,
        }
    }

    fn verbs(dialog: &Rebase) -> Vec<Verb> {
        dialog.plan.steps.iter().map(|step| step.verb).collect()
    }

    #[test]
    fn a_verb_goes_to_every_highlighted_commit() {
        let mut state = dialog(5);
        state.click(1, egui::Modifiers::SHIFT);
        state.click(3, egui::Modifiers::COMMAND);
        state.set_verb(Verb::Squash);
        assert_eq!(
            verbs(&state),
            [
                Verb::Squash,
                Verb::Squash,
                Verb::Pick,
                Verb::Squash,
                Verb::Pick
            ]
        );
    }

    #[test]
    fn shift_extends_a_range_and_a_plain_click_starts_over() {
        let mut state = dialog(5);
        state.click(3, egui::Modifiers::SHIFT);
        assert_eq!(
            state.picked.iter().copied().collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        state.click(2, egui::Modifiers::NONE);
        assert_eq!(state.picked.iter().copied().collect::<Vec<_>>(), [2]);
        state.click(2, egui::Modifiers::COMMAND);
        assert_eq!(state.picked.len(), 1, "the last highlighted row stays");
    }

    #[test]
    fn dragging_a_row_into_a_slot_moves_it_there() {
        let hashes = |state: &Rebase| -> Vec<String> {
            state
                .plan
                .steps
                .iter()
                .map(|step| step.hash.clone())
                .collect()
        };
        let mut state = dialog(4);
        let before = hashes(&state);
        state.move_to(0, 3);
        assert_eq!(
            hashes(&state),
            [
                before[1].clone(),
                before[2].clone(),
                before[0].clone(),
                before[3].clone()
            ]
        );
        assert_eq!(state.picked.iter().copied().collect::<Vec<_>>(), [2]);
        state.move_to(2, 0);
        assert_eq!(hashes(&state), before);
        state.move_to(1, 2);
        assert_eq!(
            hashes(&state),
            before,
            "dropping next to itself changes nothing"
        );
        state.move_to(0, 4);
        assert_eq!(hashes(&state).last(), Some(&before[0]));
    }
}
