//! The Branches tab of the bottom panel: every branch and tag on the left, and on the right what
//! the selected one has that the checked-out branch lacks, and the other way round.

use super::branches::{self, Branch, Comparison, Done, Job, Kind};
use super::panel::{clipped, paint_chevron, paint_text};
use super::rewrite_ui::{buttons, dialog};
use super::stash::Rev;
use super::{Action, App, Change, Color32, Context, FontId, Key, Receiver, RichText, Stroke, Ui};
use super::{chrome, history, mpsc, pal};
use crate::ui::menu_icons::{self, MenuIcon};
use egui::{Rect, Sense, pos2, vec2};
use std::collections::HashSet;

const ROW: f32 = 26.0;
const LIST_WIDTH: f32 = 300.0;

/// What the right half lists.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum View {
    #[default]
    Commits,
    Files,
}

/// A question the tab asks before it changes a branch.
enum Dialog {
    Create {
        start: String,
        name: String,
    },
    Rename {
        old: String,
        name: String,
    },
    Delete {
        name: String,
        kind: Kind,
        force: bool,
    },
}

/// The names a comparison was made for, so it is redone when any of them moves.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Key2 {
    current: String,
    current_hash: String,
    target: String,
    target_hash: String,
}

type Answer = (Key2, Result<Comparison, String>);

pub(crate) struct State {
    list: Vec<Branch>,
    filter: String,
    selected: Option<(Kind, String)>,
    open: HashSet<Kind>,
    view: View,
    comparison: Option<Answer>,
    job: Option<Receiver<Answer>>,
    dialog: Option<Dialog>,
    /// A change asked for while another git command was still running.
    queued: Option<Job>,
    /// The last change came from this tab, so a git error belongs here.
    failed: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            filter: String::new(),
            selected: None,
            open: HashSet::from([Kind::Local, Kind::Remote]),
            view: View::Commits,
            comparison: None,
            job: None,
            dialog: None,
            queued: None,
            failed: false,
        }
    }
}

impl State {
    /// Take the branches git listed. A comparison is read again when a branch moved.
    pub(crate) fn listed(&mut self, list: Vec<Branch>) {
        if self.list != list {
            self.comparison = None;
            self.job = None;
            self.list = list;
        }
        if let Some((kind, name)) = &self.selected
            && !self.list.iter().any(|b| b.kind == *kind && b.name == *name)
        {
            self.selected = None;
        }
        if self.selected.is_none() {
            let first = self
                .list
                .iter()
                .find(|b| b.kind == Kind::Local && !b.current)
                .or_else(|| self.list.iter().find(|b| b.current));
            self.selected = first.map(|b| (b.kind, b.name.clone()));
        }
    }

    fn current(&self) -> Option<&Branch> {
        self.list.iter().find(|b| b.current)
    }

    fn selected_branch(&self) -> Option<&Branch> {
        let (kind, name) = self.selected.as_ref()?;
        self.list
            .iter()
            .find(|b| b.kind == *kind && b.name == *name)
    }

    /// The branch the selected one is compared with: the checked-out one, or for the checked-out
    /// branch itself its upstream.
    fn base_of(&self, selected: &Branch) -> Option<(String, String)> {
        match self.current() {
            Some(current) if current.name != selected.name || selected.kind != Kind::Local => {
                Some((current.name.clone(), current.hash.clone()))
            }
            Some(_) => None,
            None => Some(("HEAD".to_owned(), String::new())),
        }
    }

    fn wanted(&self) -> Option<Key2> {
        let selected = self.selected_branch()?;
        if selected.current {
            let upstream = selected.upstream.as_ref()?;
            let other = self
                .list
                .iter()
                .find(|b| b.kind == Kind::Remote && b.name == *upstream)?;
            return Some(Key2 {
                current: selected.name.clone(),
                current_hash: selected.hash.clone(),
                target: other.name.clone(),
                target_hash: other.hash.clone(),
            });
        }
        let (current, current_hash) = self.base_of(selected)?;
        Some(Key2 {
            current,
            current_hash,
            target: selected.name.clone(),
            target_hash: selected.hash.clone(),
        })
    }

    /// Branches and tags that show under the filter, as list entries.
    fn items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        for kind in [Kind::Local, Kind::Remote, Kind::Tag] {
            let matching: Vec<usize> = self
                .list
                .iter()
                .enumerate()
                .filter(|(_, b)| b.kind == kind && b.matches(&self.filter))
                .map(|(index, _)| index)
                .collect();
            if matching.is_empty() && !self.filter.trim().is_empty() {
                continue;
            }
            let open = self.open.contains(&kind) || !self.filter.trim().is_empty();
            items.push(Item::Header(kind, matching.len()));
            if open {
                items.extend(matching.into_iter().map(Item::Row));
            }
        }
        items
    }

    fn remote_label(&self) -> String {
        let mut names: Vec<&str> = self.list.iter().filter_map(Branch::remote).collect();
        names.sort_unstable();
        names.dedup();
        match names.as_slice() {
            [only] => t!("git.branches.section.remote_of", remote = *only).into_owned(),
            _ => t!("git.branches.section.remote").into_owned(),
        }
    }
}

enum Item {
    Header(Kind, usize),
    Row(usize),
}

/// What a click in the tab asks for, handled once the tab is drawn.
enum Click {
    Select(Kind, String),
    Toggle(Kind),
    Ask(Request, Kind, String),
    View(View),
    Open(Change),
    NewBranch,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Request {
    Checkout,
    Merge,
    Rebase,
    CompareWork,
    CreateFrom,
    Rename,
    Delete,
    Push,
    Copy,
}

impl App {
    /// The tab: the branch list, then the selected branch.
    pub(crate) fn branches_view(&mut self, ui: &mut Ui, ctx: &Context) {
        self.ask_for_comparison(ctx);
        let width = ui.max_rect().width();
        let height = ui.available_height();
        let left = ui.max_rect().left();
        let top = ui.max_rect().top();
        let side = LIST_WIDTH.min(width * 0.45);
        let mut clicks = Vec::new();
        let spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(side, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(side, height));
                    ui.set_max_width(side);
                    ui.painter().rect_filled(ui.max_rect(), 0.0, pal().side);
                    self.branch_list(ui, &mut clicks);
                },
            );
            ui.painter().vline(
                left + side,
                top..=top + height,
                Stroke::new(1.0_f32, pal().line),
            );
            ui.add_space(1.0);
            let rest = width - side - 1.0;
            ui.allocate_ui_with_layout(
                vec2(rest, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(rest, height));
                    ui.set_max_width(rest);
                    ui.spacing_mut().item_spacing = spacing;
                    self.branch_details(ui, &mut clicks);
                },
            );
        });
        for click in clicks {
            self.apply_branch_click(click, ctx);
        }
    }

    /// Start reading the comparison of the selected branch when it is not read yet.
    fn ask_for_comparison(&mut self, ctx: &Context) {
        if let Some(answer) = self
            .git
            .branch_tab
            .job
            .as_ref()
            .and_then(|job| job.try_recv().ok())
        {
            self.git.branch_tab.job = None;
            if self.git.branch_tab.wanted().as_ref() == Some(&answer.0) {
                self.git.branch_tab.comparison = Some(answer);
            }
        }
        let tab = &self.git.branch_tab;
        let Some(wanted) = tab.wanted() else {
            return;
        };
        let ready = tab
            .comparison
            .as_ref()
            .is_some_and(|(key, _)| *key == wanted);
        if ready || tab.job.is_some() {
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = branches::compare(&root, &wanted.current, &wanted.target);
            let _ = sender.send((wanted, result));
            ctx.request_repaint();
        });
        self.git.branch_tab.job = Some(receiver);
    }

    // --- The list ------------------------------------------------------------------------------

    fn branch_list(&mut self, ui: &mut Ui, clicks: &mut Vec<Click>) {
        let atlas = self.icon_atlas.clone();
        ui.allocate_ui(vec2(ui.available_width(), 40.0), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                let field = ui.available_width() - 35.0 - 10.0 - 6.0;
                chrome::search_field(
                    ui,
                    atlas.as_ref(),
                    egui::TextEdit::singleline(&mut self.git.branch_tab.filter)
                        .hint_text(t!("git.branches.filter"))
                        .font(FontId::proportional(12.5)),
                    vec2(field, 26.0),
                );
                let (rect, response) = ui.allocate_exact_size(vec2(35.0, 26.0), Sense::click());
                square_button(ui, rect, &response);
                menu_icons::paint(
                    ui,
                    Rect::from_center_size(rect.center(), vec2(15.0, 15.0)),
                    MenuIcon::GitBranchPlus,
                    pal().ink,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        true,
                        t!("git.branches.new_tooltip"),
                    )
                });
                if response
                    .on_hover_text(t!("git.branches.new_tooltip"))
                    .clicked()
                {
                    clicks.push(Click::NewBranch);
                }
            });
        });
        // The sections would move down as soon as the branches are listed above them.
        let items = if self.git.loaded {
            self.git.branch_tab.items()
        } else {
            Vec::new()
        };
        if items.is_empty() {
            ui.add_space(8.0);
            let message = if self.git.loaded {
                t!("git.branches.none")
            } else {
                t!("git.branches.loading")
            };
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(message).color(pal().muted));
            });
            return;
        }
        let remote_label = self.git.branch_tab.remote_label();
        let tab = &self.git.branch_tab;
        let busy = self.git.busy() || self.git.blocked();
        egui::ScrollArea::vertical()
            .id_salt("branch-list")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, items.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for item in &items[range] {
                    match item {
                        Item::Header(kind, count) => {
                            let open = tab.open.contains(kind) || !tab.filter.trim().is_empty();
                            let title = match kind {
                                Kind::Local => t!("git.branches.section.local").into_owned(),
                                Kind::Remote => remote_label.clone(),
                                Kind::Tag => t!("git.branches.section.tags").into_owned(),
                            };
                            if header(ui, &title, *count, open) {
                                clicks.push(Click::Toggle(*kind));
                            }
                        }
                        Item::Row(index) => {
                            let branch = &tab.list[*index];
                            let selected = tab.selected.as_ref().is_some_and(|(kind, name)| {
                                *kind == branch.kind && *name == branch.name
                            });
                            let response = branch_row(ui, branch, selected);
                            if response.clicked() {
                                clicks.push(Click::Select(branch.kind, branch.name.clone()));
                            }
                            response.context_menu(|ui| {
                                branch_menu(ui, branch, busy, clicks);
                            });
                        }
                    }
                }
            });
    }

    // --- The selected branch -------------------------------------------------------------------

    fn branch_details(&mut self, ui: &mut Ui, clicks: &mut Vec<Click>) {
        let Some(selected) = self.git.branch_tab.selected_branch().cloned() else {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(RichText::new(t!("git.branches.select")).color(pal().muted));
            });
            return;
        };
        let width = ui.available_width();
        let current = self.git.branch_tab.current().cloned();
        let comparison = self.git.branch_tab.comparison.clone();
        let target = self.git.branch_tab.wanted().map(|key| key.target);
        let files = match &comparison {
            Some((_, Ok(result))) => Some(result.files.files.len()),
            _ => None,
        };
        title_row(
            ui,
            &selected,
            current.as_ref(),
            self.git.branch_tab.view,
            files,
            clicks,
        );
        let busy = self.git.busy() || self.git.blocked();
        Self::action_row(ui, &selected, current.as_ref(), busy, clicks);
        let line = ui.cursor().top();
        ui.painter().hline(
            ui.max_rect().x_range(),
            line,
            Stroke::new(1.0_f32, pal().line),
        );
        ui.add_space(1.0);
        if self.git.branch_tab.failed
            && let Some(error) = &self.git.error
        {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(14, 6))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(error).color(pal().error).size(12.0))
                            .selectable(true)
                            .wrap(),
                    );
                });
        }
        match (&comparison, target) {
            (_, None) => {
                note(
                    ui,
                    &if selected.current {
                        t!("git.branches.no_upstream")
                    } else {
                        t!("git.branches.detached")
                    },
                );
            }
            (None, Some(_)) => {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.spinner();
                });
            }
            (Some((_, Err(error))), _) => {
                note_error(ui, error);
            }
            (Some((_, Ok(result))), _) => match self.git.branch_tab.view {
                View::Commits => commit_columns(ui, result, width),
                View::Files => file_list(ui, result, clicks),
            },
        }
    }

    fn action_row(
        ui: &mut Ui,
        selected: &Branch,
        current: Option<&Branch>,
        busy: bool,
        clicks: &mut Vec<Click>,
    ) {
        let base = current.map_or_else(|| "HEAD".to_owned(), |b| b.name.clone());
        let free = !selected.current && !busy;
        let buttons = [
            (
                MenuIcon::Check,
                t!("git.branches.checkout").into_owned(),
                Request::Checkout,
                free,
                false,
                t!(
                    "git.branches.checkout_tooltip",
                    branch = selected.name.as_str()
                )
                .into_owned(),
            ),
            (
                MenuIcon::GitMerge,
                t!("git.branches.merge").into_owned(),
                Request::Merge,
                free,
                false,
                t!(
                    "git.branches.merge_tooltip",
                    branch = selected.name.as_str(),
                    current = base.as_str()
                )
                .into_owned(),
            ),
            (
                MenuIcon::GitRebase,
                t!("git.branches.rebase", branch = selected.name.as_str()).into_owned(),
                Request::Rebase,
                free,
                true,
                t!(
                    "git.branches.rebase_tooltip",
                    current = base.as_str(),
                    branch = selected.name.as_str()
                )
                .into_owned(),
            ),
            (
                MenuIcon::GitCompare,
                t!("git.branches.compare_work").into_owned(),
                Request::CompareWork,
                true,
                false,
                t!(
                    "git.branches.compare_work_tooltip",
                    branch = selected.name.as_str()
                )
                .into_owned(),
            ),
        ];
        // Labels give way to bare icons, last button first, until the row fits.
        let widths: Vec<f32> = buttons
            .iter()
            .map(|button| button_width(ui, &button.1))
            .collect();
        let room = ui.available_width() - 12.0 - 12.0 - 35.0 - 6.0 * buttons.len() as f32;
        let mut compact = 0;
        let mut needed: f32 = widths.iter().sum();
        while needed > room && compact < buttons.len() {
            compact += 1;
            let index = buttons.len() - compact;
            needed += ICON_BUTTON - widths[index];
        }
        let shown_from = buttons.len() - compact;
        ui.allocate_ui(vec2(ui.available_width(), 36.0), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                for (index, (icon, label, request, enabled, lit, tooltip)) in
                    buttons.iter().enumerate()
                {
                    let response =
                        tool_button(ui, *icon, label, *enabled, *lit, index >= shown_from)
                            .on_hover_text(tooltip);
                    if response.clicked() {
                        clicks.push(Click::Ask(*request, selected.kind, selected.name.clone()));
                    }
                }
                let (rect, response) = ui.allocate_exact_size(vec2(35.0, 26.0), Sense::click());
                square_button(ui, rect, &response);
                paint_ellipsis(ui, rect.center(), pal().ink);
                let response = response.on_hover_text(t!("git.branches.more"));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, t!("git.branches.more"))
                });
                egui::Popup::menu(&response).show(|ui| {
                    branch_menu(ui, selected, busy, clicks);
                });
            });
        });
    }

    // --- Doing what was asked ------------------------------------------------------------------

    fn apply_branch_click(&mut self, click: Click, ctx: &Context) {
        match click {
            Click::Select(kind, name) => {
                self.git.branch_tab.selected = Some((kind, name));
                self.git.branch_tab.comparison = None;
                self.git.branch_tab.job = None;
            }
            Click::Toggle(kind) => {
                if !self.git.branch_tab.open.remove(&kind) {
                    self.git.branch_tab.open.insert(kind);
                }
            }
            Click::View(view) => self.git.branch_tab.view = view,
            Click::Open(change) => self.open_branch_file(change, ctx),
            Click::NewBranch => {
                let start = self
                    .git
                    .branch_tab
                    .selected_branch()
                    .or_else(|| self.git.branch_tab.current())
                    .map_or_else(|| "HEAD".to_owned(), |b| b.name.clone());
                self.git.branch_tab.dialog = Some(Dialog::Create {
                    start,
                    name: String::new(),
                });
            }
            Click::Ask(request, kind, name) => self.branch_request(request, kind, name, ctx),
        }
    }

    fn branch_request(&mut self, request: Request, kind: Kind, name: String, ctx: &Context) {
        let job = match request {
            Request::Checkout => Job::Checkout { name, kind },
            Request::Merge => Job::Merge(name),
            Request::Rebase => Job::Rebase(name),
            Request::Push => Job::Push { name },
            Request::CompareWork => {
                self.compare_sides(Rev::Ref(name), Rev::Work);
                return;
            }
            Request::Copy => {
                ctx.copy_text(name);
                return;
            }
            Request::CreateFrom => {
                self.git.branch_tab.dialog = Some(Dialog::Create {
                    start: name,
                    name: String::new(),
                });
                return;
            }
            Request::Rename => {
                self.git.branch_tab.dialog = Some(Dialog::Rename {
                    old: name.clone(),
                    name,
                });
                return;
            }
            Request::Delete => {
                self.git.branch_tab.dialog = Some(Dialog::Delete {
                    name,
                    kind,
                    force: false,
                });
                return;
            }
        };
        self.run_branch(job, ctx);
    }

    fn run_branch(&mut self, job: Job, ctx: &Context) {
        self.git.error = None;
        self.git.branch_tab.failed = true;
        if self.git.busy() {
            // `run_git` drops what it is given while a command runs, so it waits its turn.
            self.git.branch_tab.queued = Some(job);
            ctx.request_repaint();
        } else {
            self.run_git(Action::Branch(job), ctx);
        }
    }

    /// Show one file of the comparison in the diff tab.
    fn open_branch_file(&mut self, change: Change, ctx: &Context) {
        let Some((key, Ok(_))) = self.git.branch_tab.comparison.clone() else {
            return;
        };
        let sides = (key.current.clone(), key.target.clone());
        let title = t!("git.diff.compare", base = key.current.as_str()).into_owned();
        self.open_rev_diff(
            Rev::Ref(key.current),
            Rev::Ref(key.target),
            (sides, title),
            change,
            ctx,
        );
    }

    /// Say what a finished change did.
    pub(super) fn branch_done(&mut self, done: Done) {
        let stopped = self
            .git
            .status
            .as_ref()
            .is_some_and(|status| status.operation.is_some());
        self.git.branch_tab.comparison = None;
        self.git.branch_tab.job = None;
        self.git.branch_tab.failed = false;
        self.status = match done {
            Done::Merge | Done::Rebase if stopped => t!("git.rewrite.done.stopped"),
            Done::Checkout => t!("git.branches.done.checkout"),
            Done::Create => t!("git.branches.done.create"),
            Done::Rename => t!("git.branches.done.rename"),
            Done::Delete => t!("git.branches.done.delete"),
            Done::Push => t!("git.branches.done.push"),
            Done::Merge => t!("git.branches.done.merge"),
            Done::Rebase => t!("git.branches.done.rebase"),
        }
        .into_owned();
        if !matches!(done, Done::Delete | Done::Rename | Done::Push) {
            self.reload_open_tabs();
        }
        if matches!(done, Done::Merge | Done::Rebase | Done::Checkout) {
            self.git.history_selected = None;
            self.git.history_detail = None;
        }
    }

    // --- Dialogs -------------------------------------------------------------------------------

    /// Draw the question that is open.
    pub(crate) fn branches_window(&mut self, ctx: &Context) {
        if self.git.branch_tab.queued.is_some() {
            if self.git.busy() {
                ctx.request_repaint();
            } else if let Some(job) = self.git.branch_tab.queued.take() {
                self.run_git(Action::Branch(job), ctx);
            }
        }
        let Some(open) = self.git.branch_tab.dialog.take() else {
            return;
        };
        let (keep, job) = match open {
            Dialog::Create { start, name } => create_window(ctx, start, name),
            Dialog::Rename { old, name } => rename_window(ctx, old, name),
            Dialog::Delete { name, kind, force } => delete_window(ctx, name, kind, force),
        };
        self.git.branch_tab.dialog = keep;
        if let Some(job) = job {
            self.run_branch(job, ctx);
        }
    }
}

// --- Drawing the pieces ------------------------------------------------------------------------

fn square_button(ui: &Ui, rect: Rect, response: &egui::Response) {
    let fill = if response.hovered() {
        pal().hover
    } else {
        pal().card
    };
    ui.painter().rect(
        rect,
        6.0,
        fill,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
}

fn paint_ellipsis(ui: &Ui, center: egui::Pos2, color: Color32) {
    for dx in [-4.5_f32, 0.0, 4.5] {
        ui.painter()
            .circle_filled(center + vec2(dx, 0.0), 1.2, color);
    }
}

/// A button of the action row: an icon and a label. The `lit` one fills with the accent under
/// the pointer, as in the mockup.
/// The width of a button with its label.
fn button_width(ui: &Ui, label: &str) -> f32 {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), pal().ink);
    galley.size().x + 8.0 + 16.0 + 6.0 + 10.0
}

/// The width of a button that shows only its icon.
const ICON_BUTTON: f32 = 35.0;

/// A button of the action row: an icon and a label, or the icon alone when the row is narrow.
/// The `lit` one is the main step and is filled with the accent, as in the mockup.
fn tool_button(
    ui: &mut Ui,
    icon: MenuIcon,
    label: &str,
    enabled: bool,
    lit: bool,
    compact: bool,
) -> egui::Response {
    let width = if compact {
        ICON_BUTTON
    } else {
        button_width(ui, label)
    };
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 26.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let hot = enabled && response.hovered();
    let (fill, stroke, ink) = if lit && enabled {
        let fill = if hot {
            pal().accent.lerp_to_gamma(pal().ink, 0.2)
        } else {
            pal().accent
        };
        (fill, pal().accent, pal().on_accent)
    } else if hot {
        (pal().hover, pal().line, pal().ink)
    } else {
        (pal().card, pal().line, pal().ink)
    };
    let ink = if enabled {
        ink
    } else {
        pal().muted.gamma_multiply(0.55)
    };
    let galley = (!compact).then(|| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), ink)
    });
    ui.painter().rect(
        rect,
        6.0,
        fill,
        Stroke::new(1.0_f32, stroke),
        egui::StrokeKind::Inside,
    );
    let icon_x = if compact {
        rect.center().x
    } else {
        rect.left() + 16.0
    };
    menu_icons::paint(
        ui,
        Rect::from_center_size(pos2(icon_x, rect.center().y), vec2(14.0, 14.0)),
        icon,
        ink,
    );
    if let Some(galley) = galley {
        ui.painter().galley(
            pos2(
                rect.left() + 8.0 + 16.0 + 6.0,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            ink,
        );
    }
    response
}

fn header(ui: &mut Ui, title: &str, count: usize, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, title));
    ui.painter().rect_filled(rect, 0.0, pal().rail);
    let y = rect.center().y;
    paint_chevron(ui, pos2(rect.left() + 18.0, y), open, pal().muted);
    // The mockup sets the section names in capitals on the dark theme and in sentence case on
    // the light one.
    let (title, size) = if pal().is_light() {
        (title.to_owned(), 11.5)
    } else {
        (title.to_uppercase(), 10.5)
    };
    let galley = clipped(
        ui,
        &title,
        FontId::proportional(size),
        pal().muted,
        rect.width() - 60.0,
    );
    let end = paint_text(ui, galley, rect.left() + 32.0, y);
    let number =
        ui.painter()
            .layout_no_wrap(count.to_string(), FontId::proportional(10.5), pal().muted);
    ui.painter().galley(
        pos2(end + 8.0, y - number.size().y / 2.0),
        number,
        pal().muted,
    );
    response.clicked()
}

fn branch_row(ui: &mut Ui, branch: &Branch, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, &branch.name)
    });
    if selected {
        ui.painter().rect_filled(rect, 0.0, pal().active);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().hover);
    }
    let y = rect.center().y;
    let ink = if selected {
        pal().active_ink
    } else {
        pal().ink
    };
    let icon = if branch.current {
        MenuIcon::Check
    } else {
        match branch.kind {
            Kind::Local => MenuIcon::GitBranch,
            Kind::Remote => MenuIcon::Cloud,
            Kind::Tag => MenuIcon::Tag,
        }
    };
    let tint = if branch.current {
        pal().green
    } else {
        pal().muted
    };
    menu_icons::paint(
        ui,
        Rect::from_center_size(pos2(rect.left() + 19.0, y), vec2(14.0, 14.0)),
        icon,
        tint,
    );
    // Counters sit at the right edge; the name takes what is left and is cut with an ellipsis.
    let mut right = rect.right() - 12.0;
    if branch.kind == Kind::Local {
        for (up, count) in [(false, branch.behind), (true, branch.ahead)] {
            if count > 0 {
                right = counter(ui, right, y, up, count) - 4.0;
            }
        }
    }
    let galley = clipped(
        ui,
        &branch.name,
        FontId::proportional(12.5),
        ink,
        right - (rect.left() + 34.0) - 4.0,
    );
    let truncated = galley.size().x
        < ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(branch.name.clone(), FontId::proportional(12.5), ink)
                .size()
                .x
        });
    paint_text(ui, galley, rect.left() + 34.0, y);
    if truncated || branch.upstream.is_some() || branch.gone {
        response.on_hover_text(branch_tooltip(branch))
    } else {
        response
    }
}

fn branch_tooltip(branch: &Branch) -> String {
    let mut lines = vec![branch.name.clone()];
    if let Some(upstream) = &branch.upstream {
        lines.push(if branch.gone {
            t!("git.branches.tip.gone", upstream = upstream.as_str()).into_owned()
        } else {
            t!(
                "git.branches.tip.tracks",
                upstream = upstream.as_str(),
                ahead = branch.ahead,
                behind = branch.behind
            )
            .into_owned()
        });
    }
    lines.join("\n")
}

/// An arrow and a number in a small pill, whose right edge is at `right`; returns its left edge.
fn counter(ui: &Ui, right: f32, y: f32, up: bool, count: usize) -> f32 {
    let galley =
        ui.painter()
            .layout_no_wrap(count.to_string(), FontId::proportional(10.5), pal().muted);
    let width = galley.size().x + 8.0 + 11.0 + 3.0;
    let rect = Rect::from_min_size(pos2(right - width, y - 8.0), vec2(width, 16.0));
    ui.painter().rect_filled(rect, 8.0, pal().soft_line);
    paint_arrow(ui, pos2(rect.left() + 9.0, y), up, pal().muted);
    ui.painter().galley(
        pos2(rect.left() + 8.0 + 11.0, y - galley.size().y / 2.0),
        galley,
        pal().muted,
    );
    rect.left()
}

fn paint_arrow(ui: &Ui, center: egui::Pos2, up: bool, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    let s = if up { -1.0 } else { 1.0 };
    ui.painter().line_segment(
        [center + vec2(0.0, -3.5 * s), center + vec2(0.0, 3.5 * s)],
        stroke,
    );
    ui.painter().line(
        vec![
            center + vec2(-2.6, 0.9 * s),
            center + vec2(0.0, 3.5 * s),
            center + vec2(2.6, 0.9 * s),
        ],
        stroke,
    );
}

fn branch_menu(ui: &mut Ui, branch: &Branch, busy: bool, clicks: &mut Vec<Click>) {
    let here = branch.current;
    let mut ask = |ui: &mut Ui, request: Request, label: String, enabled: bool| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            clicks.push(Click::Ask(request, branch.kind, branch.name.clone()));
            ui.close();
        }
    };
    ask(
        ui,
        Request::Checkout,
        t!("git.branches.checkout").into_owned(),
        !here && !busy,
    );
    ask(
        ui,
        Request::Merge,
        t!("git.branches.merge").into_owned(),
        !here && !busy,
    );
    ask(
        ui,
        Request::Rebase,
        t!("git.branches.rebase", branch = branch.name.as_str()).into_owned(),
        !here && !busy,
    );
    ask(
        ui,
        Request::CompareWork,
        t!("git.branches.compare_work").into_owned(),
        true,
    );
    ui.separator();
    ask(
        ui,
        Request::CreateFrom,
        t!("git.branches.create_from").into_owned(),
        !busy,
    );
    ask(
        ui,
        Request::Rename,
        t!("git.branches.rename").into_owned(),
        branch.kind == Kind::Local && !busy,
    );
    ask(
        ui,
        Request::Push,
        t!("git.branches.push").into_owned(),
        branch.kind == Kind::Local && !busy,
    );
    ask(
        ui,
        Request::Delete,
        t!("git.branches.delete").into_owned(),
        !here && !busy,
    );
    ui.separator();
    ask(
        ui,
        Request::Copy,
        t!("git.branches.copy_name").into_owned(),
        true,
    );
}

fn title_row(
    ui: &mut Ui,
    selected: &Branch,
    current: Option<&Branch>,
    view: View,
    files: Option<usize>,
    clicks: &mut Vec<Click>,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 54.0), Sense::hover());
    let y = rect.center().y;
    let icon = match selected.kind {
        Kind::Local => MenuIcon::GitBranch,
        Kind::Remote => MenuIcon::Cloud,
        Kind::Tag => MenuIcon::Tag,
    };
    menu_icons::paint(
        ui,
        Rect::from_center_size(pos2(rect.left() + 21.0, y), vec2(16.0, 16.0)),
        icon,
        pal().accent,
    );
    // The segmented switch between commits and files sits at the right edge.
    let switch_width = 150.0;
    let show_switch = width > 520.0;
    let text_width = width
        - 40.0
        - 14.0
        - if show_switch {
            switch_width + 12.0
        } else {
            0.0
        };
    let name = clipped(
        ui,
        &selected.name,
        FontId::proportional(15.0),
        pal().ink,
        text_width * 0.55,
    );
    let name_end = paint_text(ui, name, rect.left() + 38.0, y);
    let note = subtitle(selected, current);
    let sub = clipped(
        ui,
        &note,
        FontId::proportional(12.0),
        pal().muted,
        (rect.left() + 38.0 + text_width) - name_end - 14.0,
    );
    let sub_rect = Rect::from_min_size(
        pos2(name_end + 10.0, y - sub.size().y / 2.0 + 1.0),
        sub.size(),
    );
    ui.painter().galley(sub_rect.min, sub, pal().muted);
    ui.interact(
        Rect::from_min_max(rect.min, pos2(rect.left() + 38.0 + text_width, rect.max.y)),
        ui.scope_id().with("branch-title"),
        Sense::hover(),
    )
    .on_hover_text(format!("{}\n{note}", selected.name));
    if show_switch {
        let switch = Rect::from_min_size(
            pos2(rect.right() - 12.0 - switch_width, y - 13.0),
            vec2(switch_width, 26.0),
        );
        let files_label = files.map_or_else(
            || t!("git.branches.files").into_owned(),
            |count| format!("{} {count}", t!("git.branches.files")),
        );
        segmented(
            ui,
            switch,
            view,
            &[
                (View::Commits, t!("git.branches.commits").into_owned()),
                (View::Files, files_label),
            ],
            clicks,
        );
    }
}

fn subtitle(selected: &Branch, current: Option<&Branch>) -> String {
    let compared = match (selected.current, &selected.upstream) {
        (true, Some(upstream)) => {
            t!("git.branches.compared", base = upstream.as_str()).into_owned()
        }
        (true, None) => String::new(),
        _ => t!(
            "git.branches.compared",
            base = current.map_or("HEAD", |b| b.name.as_str())
        )
        .into_owned(),
    };
    let what = match (selected.kind, &selected.upstream) {
        (Kind::Local, Some(upstream)) => {
            t!("git.branches.tracks", upstream = upstream.as_str()).into_owned()
        }
        (Kind::Local, None) => t!("git.branches.local_only").into_owned(),
        (Kind::Remote, _) => t!("git.branches.remote_branch").into_owned(),
        (Kind::Tag, _) => t!("git.branches.tag").into_owned(),
    };
    if compared.is_empty() {
        what
    } else {
        format!("{what} \u{b7} {compared}")
    }
}

fn segmented(
    ui: &mut Ui,
    rect: Rect,
    view: View,
    entries: &[(View, String)],
    clicks: &mut Vec<Click>,
) {
    ui.painter().rect(
        rect,
        6.0,
        pal().card,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    let each = rect.width() / entries.len() as f32;
    for (index, (kind, label)) in entries.iter().enumerate() {
        let part = Rect::from_min_size(
            pos2(rect.left() + each * index as f32, rect.top()),
            vec2(each, rect.height()),
        );
        let response = ui.interact(
            part,
            ui.scope_id().with(("branch-view", index)),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, view == *kind, label)
        });
        if view == *kind {
            ui.painter()
                .rect_filled(part.shrink(2.0), 4.0, pal().active);
        }
        let ink = if view == *kind {
            pal().active_ink
        } else {
            pal().muted
        };
        let galley = ui
            .painter()
            .layout_no_wrap(label.clone(), FontId::proportional(12.0), ink);
        ui.painter()
            .galley(part.center() - galley.size() / 2.0, galley, ink);
        if response.clicked() {
            clicks.push(Click::View(*kind));
        }
    }
}

fn note(ui: &mut Ui, text: &str) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.label(RichText::new(text).color(pal().muted));
    });
}

fn note_error(ui: &mut Ui, text: &str) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.add(egui::Label::new(RichText::new(text).color(pal().error).monospace()).wrap());
    });
}

/// The commits only the checked-out branch has next to those only the selected one has.
fn commit_columns(ui: &mut Ui, result: &Comparison, width: f32) {
    let height = ui.available_height();
    let half = (width / 2.0).floor();
    let now = history::now();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let sides = [
            Side {
                up: true,
                lines: &result.only_current,
                total: result.current_total,
                name: &result.current,
                tint: pal().green,
            },
            Side {
                up: false,
                lines: &result.only_target,
                total: result.target_total,
                name: &result.target,
                tint: pal().amber,
            },
        ];
        for (index, side) in sides.iter().enumerate() {
            let size = vec2(if index == 0 { half } else { width - half }, height);
            ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_size(size);
                ui.set_max_width(size.x);
                column(ui, side, now, index);
            });
            if index == 0 {
                let x = ui.min_rect().right();
                ui.painter().vline(
                    x,
                    ui.max_rect().top()..=ui.max_rect().top() + height,
                    Stroke::new(1.0_f32, pal().line),
                );
            }
        }
    });
}

/// One half of the commit view.
struct Side<'a> {
    /// Commits only the checked-out branch has, which point up.
    up: bool,
    lines: &'a [branches::Line],
    /// How many commits the side has, more than `lines` when the list was cut.
    total: usize,
    name: &'a str,
    tint: Color32,
}

fn column(ui: &mut Ui, side: &Side<'_>, now: i64, index: usize) {
    let Side {
        up,
        lines,
        total,
        name,
        tint,
    } = *side;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let title = t!("git.branches.only_in", count = total, branch = name);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, &title));
    ui.painter()
        .rect_filled(rect, 0.0, pal().terminal.lerp_to_gamma(tint, 0.14));
    let y = rect.center().y;
    paint_arrow(ui, pos2(rect.left() + 18.0, y), up, tint);
    let title = clipped(
        ui,
        &title,
        FontId::proportional(12.0),
        pal().ink,
        rect.width() - 44.0,
    );
    paint_text(ui, title, rect.left() + 32.0, y);
    if lines.is_empty() {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(
                RichText::new(t!("git.branches.nothing"))
                    .color(pal().muted)
                    .size(12.0),
            );
        });
        return;
    }
    let more = total.saturating_sub(lines.len());
    egui::ScrollArea::vertical()
        .id_salt(("branch-commits", index))
        .auto_shrink([false, false])
        .show_rows(ui, ROW, lines.len() + usize::from(more > 0), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in range {
                if let Some(line) = lines.get(row) {
                    commit_line(ui, line, now);
                    continue;
                }
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                let galley = ui.painter().layout_no_wrap(
                    t!("git.branches.more_commits", count = more).into_owned(),
                    FontId::proportional(12.0),
                    pal().muted,
                );
                ui.painter().galley(
                    pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
                    galley,
                    pal().muted,
                );
            }
        });
}

fn commit_line(ui: &mut Ui, line: &branches::Line, now: i64) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListItem, true, &line.subject));
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().hover);
    }
    let y = rect.center().y;
    let hash =
        ui.painter()
            .layout_no_wrap(line.short.clone(), FontId::monospace(11.0), pal().accent);
    let hash_width = hash.size().x;
    ui.painter().galley(
        pos2(rect.left() + 12.0, y - hash.size().y / 2.0),
        hash,
        pal().accent,
    );
    let ago = ui.painter().layout_no_wrap(
        history::ago(line.time, now),
        FontId::proportional(11.5),
        pal().muted,
    );
    let ago_x = rect.right() - 12.0 - ago.size().x;
    ui.painter()
        .galley(pos2(ago_x, y - ago.size().y / 2.0), ago, pal().muted);
    let left = rect.left() + 12.0 + hash_width + 12.0;
    let subject = clipped(
        ui,
        &line.subject,
        FontId::proportional(12.5),
        pal().ink,
        ago_x - left - 10.0,
    );
    let cut = subject.size().x
        < ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(line.subject.clone(), FontId::proportional(12.5), pal().ink)
                .size()
                .x
        });
    paint_text(ui, subject, left, y);
    if cut || response.hovered() {
        response.on_hover_text(format!("{}\n{}", line.short, line.subject));
    }
}

/// The files that differ between the two branches, with their line counts.
fn file_list(ui: &mut Ui, result: &Comparison, clicks: &mut Vec<Click>) {
    if result.files.files.is_empty() {
        note(ui, &t!("git.branches.no_files"));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("branch-files")
        .auto_shrink([false, false])
        .show_rows(ui, ROW, result.files.files.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for change in &result.files.files[range] {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, 0.0, pal().hover);
                }
                let y = rect.center().y;
                let mark = change.mark.to_string();
                let letter = ui.painter().layout_no_wrap(
                    mark,
                    FontId::monospace(11.0),
                    super::mark_color(change.mark),
                );
                ui.painter().galley(
                    pos2(rect.left() + 16.0, y - letter.size().y / 2.0),
                    letter,
                    pal().ink,
                );
                let mut right = rect.right() - 12.0;
                if let Some((added, removed)) = result.files.stats.get(&change.path) {
                    for (text, color) in [
                        (format!("\u{2212}{removed}"), pal().error),
                        (format!("+{added}"), pal().green),
                    ] {
                        let galley =
                            ui.painter()
                                .layout_no_wrap(text, FontId::proportional(11.5), color);
                        right -= galley.size().x;
                        ui.painter()
                            .galley(pos2(right, y - galley.size().y / 2.0), galley, color);
                        right -= 8.0;
                    }
                }
                let path = change.path.to_string_lossy();
                let galley = clipped(
                    ui,
                    &path,
                    FontId::proportional(12.5),
                    pal().ink,
                    right - rect.left() - 42.0,
                );
                paint_text(ui, galley, rect.left() + 36.0, y);
                let response = response.on_hover_text(path.as_ref());
                if response.clicked() {
                    clicks.push(Click::Open(change.clone()));
                }
            }
        });
}

// --- The questions -----------------------------------------------------------------------------

type Outcome = (Option<Dialog>, Option<Job>);

fn name_field(ui: &mut Ui, text: &mut String) -> bool {
    let input = ui.add(
        crate::theme::input(text)
            .hint_text(t!("git.rewrite.name_hint"))
            .desired_width(f32::INFINITY),
    );
    let enter = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    if !enter {
        input.request_focus();
    }
    enter
}

fn valid(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !name.contains(char::is_whitespace) && !name.starts_with('-')
}

fn create_window(ctx: &Context, start: String, mut name: String) -> Outcome {
    let mut answer = None;
    let ready = valid(&name);
    dialog(ctx, "git-branches-create").show(ctx, |ui| {
        ui.set_width(340.0);
        ui.label(
            RichText::new(t!("git.branches.create.title"))
                .size(15.0)
                .strong()
                .color(pal().ink),
        );
        ui.label(
            RichText::new(t!("git.branches.create.from", start = start.as_str()))
                .size(11.5)
                .color(pal().muted),
        );
        ui.add_space(8.0);
        let enter = name_field(ui, &mut name);
        answer = buttons(ui, &t!("git.rewrite.create"), false, ready)
            .or((ready && enter).then_some(true));
    });
    match answer {
        Some(true) => (
            None,
            Some(Job::Create {
                name: name.trim().to_owned(),
                start,
            }),
        ),
        Some(false) => (None, None),
        None => (Some(Dialog::Create { start, name }), None),
    }
}

fn rename_window(ctx: &Context, old: String, mut name: String) -> Outcome {
    let mut answer = None;
    let ready = valid(&name) && name.trim() != old;
    dialog(ctx, "git-branches-rename").show(ctx, |ui| {
        ui.set_width(340.0);
        ui.label(
            RichText::new(t!("git.branches.rename.title"))
                .size(15.0)
                .strong()
                .color(pal().ink),
        );
        ui.label(
            RichText::new(old.clone())
                .monospace()
                .size(11.5)
                .color(pal().muted),
        );
        ui.add_space(8.0);
        let enter = name_field(ui, &mut name);
        answer = buttons(ui, &t!("git.branches.rename.confirm"), false, ready)
            .or((ready && enter).then_some(true));
    });
    match answer {
        Some(true) => (
            None,
            Some(Job::Rename {
                old,
                new: name.trim().to_owned(),
            }),
        ),
        Some(false) => (None, None),
        None => (Some(Dialog::Rename { old, name }), None),
    }
}

fn delete_window(ctx: &Context, name: String, kind: Kind, mut force: bool) -> Outcome {
    let mut answer = None;
    dialog(ctx, "git-branches-delete").show(ctx, |ui| {
        ui.set_width(340.0);
        let title = match kind {
            Kind::Local => t!("git.branches.delete.title_branch"),
            Kind::Remote => t!("git.branches.delete.title_remote"),
            Kind::Tag => t!("git.branches.delete.title_tag"),
        };
        ui.label(RichText::new(title).size(15.0).strong().color(pal().ink));
        ui.label(
            RichText::new(name.clone())
                .monospace()
                .size(11.5)
                .color(pal().muted),
        );
        if kind == Kind::Remote {
            ui.add_space(6.0);
            ui.label(
                RichText::new(t!("git.branches.delete.remote_note"))
                    .size(12.0)
                    .color(pal().amber),
            );
        }
        if kind == Kind::Local {
            ui.add_space(8.0);
            ui.checkbox(&mut force, t!("git.branches.delete.force"));
        }
        answer = buttons(ui, &t!("git.branches.delete.confirm"), true, true);
    });
    match answer {
        Some(true) => (None, Some(Job::Delete { name, kind, force })),
        Some(false) => (None, None),
        None => (Some(Dialog::Delete { name, kind, force }), None),
    }
}
