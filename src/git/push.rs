//! The push dialog: the commits that would go out, where they go, the options, and the way out
//! of a rejected push.

use super::remote::{self, Failure, Outgoing, PullStrategy, PushOptions, Rejection};
use super::{Action, App, Context, Path, RichText, Status, pal};

/// Where the dialog is in its life.
#[derive(Debug, Eq, PartialEq)]
enum State {
    Editing,
    Running,
    Rejected {
        reason: Rejection,
        detail: String,
    },
    Failed(String),
    /// The push went through; the text is what git and the hooks printed.
    Done(String),
    /// The remote's commits were joined; push again.
    Integrated,
}

pub(super) struct Dialog {
    remotes: Vec<String>,
    remote: String,
    branch: String,
    outgoing: Vec<Outgoing>,
    outgoing_error: Option<String>,
    /// The remote and branch the commit list was read for.
    listed: (String, String),
    set_upstream: bool,
    tags: bool,
    lease: bool,
    hooks: Vec<String>,
    state: State,
}

enum Event {
    Push(PushOptions),
    Integrate(PullStrategy),
    Close,
}

impl Dialog {
    pub(super) fn open(root: &Path, status: &Status) -> Self {
        let remotes = remote::remotes(root);
        let current = status.branch.clone().unwrap_or_default();
        let (remote, branch) = status
            .upstream
            .as_deref()
            .and_then(|upstream| {
                remotes.iter().find_map(|name| {
                    let rest = upstream.strip_prefix(name.as_str())?.strip_prefix('/')?;
                    Some((name.clone(), rest.to_owned()))
                })
            })
            .unwrap_or_else(|| {
                let first = remotes
                    .iter()
                    .find(|name| name.as_str() == "origin")
                    .or(remotes.first())
                    .cloned()
                    .unwrap_or_default();
                (first, current)
            });
        let mut dialog = Self {
            remotes,
            remote,
            branch,
            outgoing: Vec::new(),
            outgoing_error: None,
            listed: (String::new(), String::new()),
            set_upstream: status.upstream.is_none(),
            tags: false,
            lease: false,
            hooks: remote::installed_hooks(root, &["pre-push"]),
            state: State::Editing,
        };
        dialog.refresh(root);
        dialog
    }

    /// The dialog opened because a push was rejected somewhere else, such as Commit and push.
    pub(super) fn rejected(mut self, reason: Rejection, detail: String) -> Self {
        self.state = State::Rejected { reason, detail };
        self
    }

    fn target(&self) -> (String, String) {
        (self.remote.clone(), self.branch.trim().to_owned())
    }

    fn refresh(&mut self, root: &Path) {
        self.listed = self.target();
        let (remote, branch) = &self.listed;
        match remote::outgoing(root, remote, branch) {
            Ok(list) => {
                self.outgoing = list;
                self.outgoing_error = None;
            }
            Err(error) => {
                self.outgoing.clear();
                self.outgoing_error = Some(error);
            }
        }
    }

    pub(super) fn start(&mut self) {
        self.state = State::Running;
    }

    /// The outcome of a push that ran from anywhere.
    pub(super) fn pushed(&mut self, outcome: Result<String, Failure>) {
        self.state = match outcome {
            Ok(log) => State::Done(log),
            Err(Failure::Rejected { reason, detail }) => State::Rejected { reason, detail },
            Err(Failure::Other(message)) => State::Failed(message),
        };
    }

    /// The outcome of fetching and joining the remote's commits.
    fn integrated(&mut self, root: &Path, outcome: Result<(), String>) {
        match outcome {
            Ok(()) => {
                self.lease = false;
                self.refresh(root);
                self.state = State::Integrated;
            }
            Err(message) => self.state = State::Failed(message),
        }
    }

    fn options(&self) -> PushOptions {
        PushOptions {
            target: Some(self.target()),
            set_upstream: self.set_upstream,
            tags: self.tags,
            force_with_lease: self.lease,
        }
    }

    fn can_push(&self) -> bool {
        !self.remote.is_empty()
            && !self.branch.trim().is_empty()
            && matches!(
                self.state,
                State::Editing | State::Rejected { .. } | State::Failed(_) | State::Integrated
            )
    }

    fn show(&mut self, ctx: &Context) -> Option<Event> {
        let mut event = None;
        let mut open = true;
        egui::Window::new(t!("git.push.title"))
            .id(egui::Id::unique("git-push-dialog"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .default_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                if let State::Done(log) = &self.state {
                    ui.label(RichText::new(t!("git.push.done")).color(pal().green));
                    output(ui, log, &self.hooks);
                    if ui.button(t!("common.close")).clicked() {
                        event = Some(Event::Close);
                    }
                    return;
                }
                ui.label(
                    RichText::new(t!("git.push.count", count = self.outgoing.len()))
                        .size(12.0)
                        .color(pal().muted),
                );
                ui.add_space(4.0);
                if let Some(chosen) = self.problem(ui) {
                    event = Some(chosen);
                }
                ui.add_space(4.0);
                self.target_row(ui);
                ui.add_space(6.0);
                self.commit_list(ui);
                ui.add_space(6.0);
                self.options_block(ui);
                ui.add_space(6.0);
                if let Some(chosen) = self.footer(ui) {
                    event = Some(chosen);
                }
            });
        if !open {
            event = Some(Event::Close);
        }
        event
    }

    /// The rejection, a failure, or the note after joining the remote's commits.
    fn problem(&mut self, ui: &mut egui::Ui) -> Option<Event> {
        let mut event = None;
        match &self.state {
            State::Rejected { reason, detail } => {
                let title = match reason {
                    Rejection::Behind => t!("git.push.rejected_behind"),
                    Rejection::Stale => t!("git.push.rejected_stale"),
                };
                ui.label(RichText::new(title).strong().color(pal().error));
                ui.label(RichText::new(detail).monospace().size(11.5));
                ui.horizontal(|ui| {
                    if ui.button(t!("git.push.fetch_rebase")).clicked() {
                        event = Some(Event::Integrate(PullStrategy::Rebase));
                    }
                    if ui.button(t!("git.push.fetch_merge")).clicked() {
                        event = Some(Event::Integrate(PullStrategy::Merge));
                    }
                });
            }
            State::Failed(message) => {
                ui.label(
                    RichText::new(t!("git.push.failed"))
                        .strong()
                        .color(pal().error),
                );
                output(ui, message, &self.hooks);
            }
            State::Integrated => {
                ui.label(RichText::new(t!("git.push.integrated")).color(pal().green));
            }
            State::Running => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t!("git.push.running"));
                });
            }
            State::Editing | State::Done(_) => {}
        }
        event
    }

    fn target_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(t!("git.push.remote"))
                        .size(11.5)
                        .color(pal().muted),
                );
                egui::ComboBox::from_id_salt("git-push-remote")
                    .selected_text(&self.remote)
                    .show_ui(ui, |ui| {
                        for name in &self.remotes {
                            ui.selectable_value(&mut self.remote, name.clone(), name);
                        }
                    });
            });
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(t!("git.push.branch"))
                        .size(11.5)
                        .color(pal().muted),
                );
                ui.add(
                    crate::theme::input(&mut self.branch)
                        .desired_width(ui.available_width().max(160.0)),
                );
            });
        });
        if self.remotes.is_empty() {
            ui.label(RichText::new(t!("git.push.no_remote")).color(pal().error));
        }
    }

    fn commit_list(&self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(t!("git.push.to_push"))
                .size(11.5)
                .strong()
                .color(pal().muted),
        );
        if let Some(error) = &self.outgoing_error {
            ui.label(RichText::new(error).color(pal().error).size(12.0));
        } else if self.outgoing.is_empty() {
            ui.label(RichText::new(t!("git.push.nothing")).color(pal().muted));
        }
        egui::ScrollArea::vertical()
            .id_salt("git-push-commits")
            .max_height(150.0)
            .show(ui, |ui| {
                for commit in &self.outgoing {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("↑").color(pal().muted));
                        ui.label(RichText::new(&commit.hash).monospace().color(pal().muted));
                        ui.add(egui::Label::new(&commit.subject).truncate());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(&commit.when).size(11.5).color(pal().muted));
                        });
                    });
                }
            });
    }

    fn options_block(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.set_upstream, t!("git.push.upstream"));
        ui.label(
            RichText::new(t!(
                "git.push.upstream_hint",
                target = format!("{}/{}", self.remote, self.branch.trim())
            ))
            .size(11.5)
            .color(pal().muted),
        );
        ui.checkbox(&mut self.tags, t!("git.push.tags"));
        ui.checkbox(&mut self.lease, t!("git.push.lease"));
        ui.label(
            RichText::new(t!("git.push.lease_hint"))
                .size(11.5)
                .color(pal().muted),
        );
    }

    fn footer(&mut self, ui: &mut egui::Ui) -> Option<Event> {
        let mut event = None;
        ui.horizontal(|ui| {
            if !self.hooks.is_empty() {
                ui.label(
                    RichText::new(t!("git.push.hook", name = self.hooks.join(", ")))
                        .size(11.5)
                        .color(pal().muted),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.lease {
                    t!("git.push.button_force")
                } else {
                    t!("git.push.button")
                };
                if ui
                    .add_enabled(
                        self.can_push(),
                        crate::theme::primary(egui::Button::new(label)),
                    )
                    .clicked()
                {
                    event = Some(Event::Push(self.options()));
                }
                if ui.button(t!("common.cancel")).clicked() {
                    event = Some(Event::Close);
                }
            });
        });
        event
    }
}

/// What a command printed, in a box that scrolls; the hooks that ran are named above it.
fn output(ui: &mut egui::Ui, text: &str, hooks: &[String]) {
    if !hooks.is_empty() {
        ui.label(
            RichText::new(t!("git.push.hook_output", name = hooks.join(", ")))
                .size(11.5)
                .color(pal().muted),
        );
    }
    egui::ScrollArea::vertical()
        .id_salt("git-push-output")
        .max_height(160.0)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).monospace().size(11.5))
                    .selectable(true)
                    .wrap(),
            );
        });
}

impl App {
    /// Open the push dialog for the current branch.
    pub(super) fn open_push_dialog(&mut self) {
        let (Some(root), Some(status)) = (
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
            self.git.status.as_ref(),
        ) else {
            return;
        };
        self.git.push_dialog = Some(Dialog::open(&root, status));
    }

    pub(crate) fn push_window(&mut self, ctx: &Context) {
        let Some(dialog) = &mut self.git.push_dialog else {
            return;
        };
        let event = dialog.show(ctx);
        let target = dialog.target();
        let stale = dialog.listed != target && dialog.state != State::Running;
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        match event {
            Some(Event::Close) => self.git.push_dialog = None,
            Some(Event::Push(options)) => {
                self.git.error = None;
                self.guarded_git(Action::Push(options), ctx);
            }
            Some(Event::Integrate(chosen)) => {
                self.git.error = None;
                self.run_git(
                    Action::Pull {
                        strategy: chosen,
                        from: Some(target),
                    },
                    ctx,
                );
            }
            None => {
                if let (true, Some(root), Some(dialog)) = (stale, root, &mut self.git.push_dialog) {
                    dialog.refresh(&root);
                }
            }
        }
    }

    /// Route the result of a push or pull: into the dialog when it is open, into a new dialog for
    /// a rejected push, and into the hook output otherwise. Returns the error the panel still
    /// has to show.
    pub(super) fn route_remote_result(
        &mut self,
        pushed: bool,
        committed: bool,
        error: Option<String>,
        log: String,
    ) -> Option<String> {
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf())?;
        if let Some(dialog) = self
            .git
            .push_dialog
            .as_mut()
            .filter(|dialog| dialog.state == State::Running)
        {
            if pushed {
                dialog.pushed(match error {
                    None => Ok(log),
                    Some(message) => Err(remote::classify(&message)),
                });
            } else {
                dialog.integrated(&root, error.map_or(Ok(()), Err));
            }
            return None;
        }
        if pushed && let Some(message) = &error {
            if let Failure::Rejected { reason, detail } = remote::classify(message) {
                if let Some(status) = &self.git.status {
                    self.git.push_dialog =
                        Some(Dialog::open(&root, status).rejected(reason, detail));
                }
                return None;
            }
            return error;
        }
        if error.is_none() && !log.is_empty() {
            let mut names = Vec::new();
            if pushed {
                names.push("pre-push");
            }
            if committed {
                names.extend(remote::COMMIT_HOOKS);
            }
            if !remote::installed_hooks(&root, &names).is_empty() {
                self.git.hook_output = Some(log);
            }
        }
        error
    }

    /// What the hooks of a commit or push printed.
    pub(crate) fn hook_window(&mut self, ctx: &Context) {
        let Some(text) = &self.git.hook_output else {
            return;
        };
        let mut open = true;
        egui::Window::new(t!("git.hooks.title"))
            .id(egui::Id::unique("git-hook-output"))
            .collapsible(false)
            .open(&mut open)
            .default_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| output(ui, text, &[]));
        if !open {
            self.git.hook_output = None;
        }
    }
}
