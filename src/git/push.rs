//! The push dialog: the commits that would go out, where they go, the options, and the way out
//! of a rejected push.

use super::remote::{self, Failure, Outgoing, PullStrategy, PushOptions, Rejection};
use super::{Action, App, Context, Path, RichText, Status, pal};
use crate::ui::menu_icons::{self, MenuIcon};
use egui::Color32;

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
        let frame = egui::Frame::new()
            .fill(pal().card)
            .stroke(egui::Stroke::new(1.0, pal().line))
            .corner_radius(12)
            .shadow(ctx.global_style().visuals.window_shadow);
        egui::Window::new(t!("git.push.title"))
            .id(egui::Id::unique("git-push-dialog"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .frame(frame)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(WIDTH);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
                if self.header(ui) {
                    event = Some(Event::Close);
                }
                if let State::Done(log) = &self.state {
                    padded(ui, 12, |ui| {
                        ui.label(RichText::new(t!("git.push.done")).color(pal().green));
                        output(ui, log, &self.hooks);
                        ui.add_space(8.0);
                        if ui.button(t!("common.close")).clicked() {
                            event = Some(Event::Close);
                        }
                    });
                    return;
                }
                if let Some(chosen) = self.problem(ui) {
                    event = Some(chosen);
                }
                padded(ui, 16, |ui| {
                    self.target_row(ui);
                    ui.add_space(12.0);
                    self.commit_list(ui);
                    ui.add_space(12.0);
                    self.options_block(ui);
                });
                let line = ui.available_rect_before_wrap();
                ui.painter().hline(
                    line.x_range(),
                    ui.cursor().top(),
                    egui::Stroke::new(1.0, pal().line),
                );
                if let Some(chosen) = padded(ui, 12, |ui| self.footer(ui)) {
                    event = Some(chosen);
                }
            });
        event
    }

    /// The icon badge, the title with the number of commits, and the close button.
    fn header(&self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        padded(ui, 14, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let (badge, _) =
                    ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
                ui.painter().rect_filled(badge, 8.0, pal().active);
                menu_icons::paint(
                    ui,
                    egui::Rect::from_center_size(badge.center(), egui::vec2(18.0, 18.0)),
                    MenuIcon::ArrowUpFromLine,
                    pal().accent,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(t!("git.push.title"))
                            .size(15.0)
                            .strong()
                            .color(pal().ink),
                    );
                    ui.label(
                        RichText::new(t!("git.push.count", count = self.outgoing.len()))
                            .size(12.0)
                            .color(pal().muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
                    let color = if response.hovered() {
                        pal().ink
                    } else {
                        pal().muted
                    };
                    menu_icons::paint(ui, rect, MenuIcon::X, color);
                    close = response.clicked();
                });
            });
        });
        close
    }

    /// The rejection, a failure, or the note after joining the remote's commits.
    fn problem(&mut self, ui: &mut egui::Ui) -> Option<Event> {
        let mut event = None;
        let tint = pal().error.gamma_multiply(0.12);
        let banner = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Frame::new()
                .fill(tint)
                .inner_margin(egui::Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.set_width(WIDTH - 40.0);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    add(ui);
                });
        };
        let headline = |ui: &mut egui::Ui, text: String| {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                menu_icons::paint(ui, rect, MenuIcon::CircleAlert, pal().error);
                ui.label(RichText::new(text).size(12.0).strong().color(pal().error));
            });
        };
        match &self.state {
            State::Rejected { reason, detail } => {
                let title = match reason {
                    Rejection::Behind => t!("git.push.rejected_behind"),
                    Rejection::Stale => t!("git.push.rejected_stale"),
                };
                banner(ui, &mut |ui| {
                    headline(ui, title.to_string());
                    ui.label(RichText::new(detail).size(11.0).color(pal().muted));
                    ui.horizontal(|ui| {
                        if icon_button(
                            ui,
                            MenuIcon::GitRebase,
                            &t!("git.push.fetch_rebase"),
                            Look::Plain,
                            true,
                        ) {
                            event = Some(Event::Integrate(PullStrategy::Rebase));
                        }
                        if icon_button(
                            ui,
                            MenuIcon::GitMerge,
                            &t!("git.push.fetch_merge"),
                            Look::Plain,
                            true,
                        ) {
                            event = Some(Event::Integrate(PullStrategy::Merge));
                        }
                    });
                });
            }
            State::Failed(message) => {
                banner(ui, &mut |ui| {
                    headline(ui, t!("git.push.failed").to_string());
                    output(ui, message, &self.hooks);
                });
            }
            State::Integrated => {
                padded(ui, 12, |ui| {
                    ui.label(RichText::new(t!("git.push.integrated")).color(pal().green));
                });
            }
            State::Running => {
                padded(ui, 12, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t!("git.push.running"));
                    });
                });
            }
            State::Editing | State::Done(_) => {}
        }
        event
    }

    fn target_row(&mut self, ui: &mut egui::Ui) {
        let label = |ui: &mut egui::Ui, text: String| {
            ui.label(RichText::new(text).size(11.0).strong().color(pal().muted));
            ui.add_space(5.0);
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.vertical(|ui| {
                label(ui, t!("git.push.remote").to_string());
                let before = ui.cursor().min;
                egui::ComboBox::from_id_salt("git-push-remote")
                    .width(140.0)
                    .selected_text(format!("\u{2003}\u{2002}{}", self.remote))
                    .show_ui(ui, |ui| {
                        for name in &self.remotes {
                            ui.selectable_value(&mut self.remote, name.clone(), name);
                        }
                    });
                let icon = egui::Rect::from_min_size(
                    before + egui::vec2(10.0, 9.0),
                    egui::vec2(14.0, 14.0),
                );
                menu_icons::paint(ui, icon, MenuIcon::Cloud, pal().muted);
            });
            ui.vertical(|ui| {
                label(ui, t!("git.push.branch").to_string());
                let response = ui.add(
                    crate::theme::input(&mut self.branch)
                        .margin(egui::Margin {
                            left: 32,
                            right: 9,
                            top: 6,
                            bottom: 6,
                        })
                        .desired_width(ui.available_width()),
                );
                let icon = egui::Rect::from_min_size(
                    response.rect.min + egui::vec2(10.0, 9.0),
                    egui::vec2(14.0, 14.0),
                );
                menu_icons::paint(ui, icon, MenuIcon::GitBranch, pal().muted);
            });
        });
        if self.remotes.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(t!("git.push.no_remote")).color(pal().error));
        }
    }

    fn commit_list(&self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0, pal().line))
            .corner_radius(8)
            .show(ui, |ui| {
                ui.set_width(WIDTH - 42.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::Frame::new()
                    .fill(pal().rail)
                    .corner_radius(egui::CornerRadius {
                        nw: 7,
                        ne: 7,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_width(WIDTH - 66.0);
                        ui.label(
                            RichText::new(t!("git.push.to_push"))
                                .size(11.0)
                                .strong()
                                .color(pal().muted),
                        );
                    });
                if let Some(error) = &self.outgoing_error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(error).color(pal().error).size(12.0));
                } else if self.outgoing.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(t!("git.push.nothing")).color(pal().muted));
                }
                egui::ScrollArea::vertical()
                    .id_salt("git-push-commits")
                    .max_height(150.0)
                    .show(ui, |ui| {
                        for commit in &self.outgoing {
                            ui.allocate_ui_with_layout(
                                egui::vec2(WIDTH - 42.0, 32.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_space(12.0);
                                    ui.label(
                                        RichText::new(&commit.when).size(11.0).color(pal().muted),
                                    );
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add_space(12.0);
                                            let (rect, _) = ui.allocate_exact_size(
                                                egui::vec2(12.0, 12.0),
                                                egui::Sense::hover(),
                                            );
                                            menu_icons::paint(
                                                ui,
                                                rect,
                                                MenuIcon::ArrowUp,
                                                pal().green,
                                            );
                                            ui.label(
                                                RichText::new(&commit.hash)
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(pal().accent),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&commit.subject)
                                                        .size(12.0)
                                                        .color(pal().ink),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                },
                            );
                        }
                    });
            });
    }

    fn options_block(&mut self, ui: &mut egui::Ui) {
        let hint = |ui: &mut egui::Ui, text: String| {
            ui.horizontal(|ui| {
                ui.add_space(26.0);
                ui.label(RichText::new(text).size(11.0).color(pal().muted));
            });
        };
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.spacing_mut().interact_size.y = 16.0;
        ui.spacing_mut().button_padding.y = 0.0;
        ui.checkbox(
            &mut self.set_upstream,
            RichText::new(t!("git.push.upstream")).size(12.0),
        );
        hint(
            ui,
            t!(
                "git.push.upstream_hint",
                target = format!("{}/{}", self.remote, self.branch.trim())
            )
            .to_string(),
        );
        ui.checkbox(
            &mut self.tags,
            RichText::new(t!("git.push.tags")).size(12.0),
        );
        ui.checkbox(
            &mut self.lease,
            RichText::new(t!("git.push.lease")).size(12.0),
        );
        hint(ui, t!("git.push.lease_hint").to_string());
    }

    fn footer(&mut self, ui: &mut egui::Ui) -> Option<Event> {
        let mut event = None;
        ui.horizontal(|ui| {
            if !self.hooks.is_empty() {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                menu_icons::paint(ui, rect, MenuIcon::ShieldCheck, pal().green);
                ui.label(
                    RichText::new(t!("git.push.hook", name = self.hooks.join(", ")))
                        .size(11.0)
                        .color(pal().muted),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.lease {
                    t!("git.push.button_force")
                } else {
                    t!("git.push.button")
                };
                if icon_button(
                    ui,
                    MenuIcon::ArrowUpFromLine,
                    &label,
                    Look::Primary,
                    self.can_push(),
                ) {
                    event = Some(Event::Push(self.options()));
                }
                if icon_button(ui, MenuIcon::X, &t!("common.cancel"), Look::Plain, true) {
                    event = Some(Event::Close);
                }
            });
        });
        event
    }
}

const WIDTH: f32 = 600.0;

/// Content inset 20 points from the sides of the dialog.
fn padded<R>(ui: &mut egui::Ui, vertical: i8, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(20, vertical))
        .show(ui, |ui| {
            ui.set_width(WIDTH - 40.0);
            add(ui)
        })
        .inner
}

#[derive(Clone, Copy)]
enum Look {
    Plain,
    Primary,
}

/// A 32 point high button with an icon before its text, as the design draws them.
fn icon_button(ui: &mut egui::Ui, icon: MenuIcon, text: &str, look: Look, enabled: bool) -> bool {
    let p = pal();
    let (fill, border, ink) = match look {
        Look::Plain => (p.card, p.line, p.ink),
        Look::Primary => (p.accent, p.accent, p.on_accent),
    };
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.0), ink);
    let size = egui::vec2(48.0 + galley.size().x, 32.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let fill = if enabled && response.hovered() {
        match look {
            Look::Plain => p.hover,
            Look::Primary => p.accent.lerp_to_gamma(Color32::WHITE, 0.16),
        }
    } else {
        fill
    };
    let fade = |color: Color32| {
        if enabled {
            color
        } else {
            color.gamma_multiply(0.45)
        }
    };
    ui.painter().rect_filled(rect, 6.0, fade(fill));
    ui.painter().rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0, fade(border)),
        egui::StrokeKind::Inside,
    );
    menu_icons::paint(
        ui,
        egui::Rect::from_min_size(rect.min + egui::vec2(14.0, 9.0), egui::vec2(14.0, 14.0)),
        icon,
        fade(ink),
    );
    ui.painter().galley(
        egui::pos2(rect.min.x + 34.0, rect.center().y - galley.size().y / 2.0),
        galley,
        fade(ink),
    );
    enabled && response.clicked()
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
