//! The branch button of the title bar: where the repository is, what waits in it, and a menu to
//! push, pull and switch.

use super::super::menu_icons::MenuIcon;
use super::super::menu_list::{self, Row, Side};
use super::super::parts::{self, Part, Strip};
use super::{Action, press, quiet};
use crate::button::ActionButton;
use crate::git::branches::Kind;
use crate::git::{PullStrategy, Standing, ago, operation::Kind as Stopped};
use crate::menu;
use crate::theme::{control, radius, text};
use crate::{App, i18n, pal};
use egui::{Popup, PopupCloseBehavior, Rect, Ui, pos2, vec2};

const MENU_WIDTH: f32 = 380.0;
/// How high the branches in the menu get before they scroll.
const LIST_HEIGHT: f32 = 260.0;
/// The name of a branch is cut where it gets wider.
const NAME: f32 = 126.0;
/// The room at the left end of the button and at its right one.
const PADDING: (f32, f32) = (8.0, 4.0);

/// `Rebase 3 of 7`, or what else waits.
fn stopped_text(kind: Option<Stopped>, step: Option<(usize, usize)>) -> String {
    let text = match (kind, step) {
        (Some(Stopped::Rebase), Some((at, all))) => {
            t!("titlebar.branch.rebase_step", at = at, all = all)
        }
        (Some(Stopped::Rebase), None) => t!("titlebar.branch.rebase"),
        (Some(Stopped::Merge), _) => t!("titlebar.branch.merge"),
        (Some(Stopped::CherryPick), _) => t!("titlebar.branch.cherry_pick"),
        (Some(Stopped::Revert), _) => t!("titlebar.branch.revert"),
        (None, _) => t!("titlebar.branch.conflicts"),
    };
    text.into_owned()
}

fn conflicts_text(count: usize) -> Option<String> {
    (count > 0).then(|| i18n::plural("titlebar.branch.conflict", count))
}

/// The branch as words, for the tooltip and a screen reader.
fn description(standing: &Standing) -> String {
    match standing {
        Standing::Branch {
            ahead,
            behind,
            changed,
            ..
        } => {
            let parts = [
                (*ahead > 0).then(|| i18n::plural("titlebar.branch.to_push", *ahead)),
                (*behind > 0).then(|| i18n::plural("titlebar.branch.to_pull", *behind)),
                changed.then(|| t!("titlebar.branch.changed").into_owned()),
            ];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
        }
        Standing::Stopped { conflicts, .. } => conflicts_text(*conflicts).unwrap_or_default(),
    }
}

fn strip(ui: &Ui, standing: &Standing, muted: bool) -> (Strip, String) {
    let p = pal();
    let ink = if muted { p.muted } else { p.ink };
    let mut shown = Vec::new();
    let label = match standing {
        Standing::Branch {
            name,
            ahead,
            behind,
            changed,
        } => {
            let label = name
                .clone()
                .unwrap_or_else(|| t!("git.detached_head").into_owned());
            shown.push(Part::Icon(MenuIcon::GitBranch, p.muted));
            shown.push(Part::Text(parts::name(ui, &label, ink, NAME)));
            for (icon, count) in [(MenuIcon::ArrowDown, behind), (MenuIcon::ArrowUp, ahead)] {
                if *count > 0 {
                    let count = parts::plain(ui, &count.to_string(), text::SMALL, p.muted);
                    shown.push(Part::Count(icon, count, p.muted));
                }
            }
            if *changed {
                shown.push(Part::Dot(if muted { p.muted } else { p.amber }, 6.0));
            }
            label
        }
        Standing::Stopped {
            operation,
            step,
            conflicts,
        } => {
            let label = stopped_text(*operation, *step);
            shown.push(Part::Icon(MenuIcon::Warning, p.amber));
            shown.push(Part::Text(parts::name(ui, &label, ink, 2.0 * NAME)));
            if let Some(conflicts) = conflicts_text(*conflicts) {
                let conflicts = parts::plain(ui, &conflicts, text::SMALL, ink);
                shown.push(Part::Text(conflicts));
            }
            label
        }
    };
    shown.push(Part::Icon(MenuIcon::ChevronDown, p.muted));
    let strip = Strip {
        parts: shown,
        gap: 6.0,
    };
    (strip, label)
}

impl App {
    /// The button in the bar from `left` on, in a repository. Returns where it ends.
    pub(super) fn branch_button(
        &self,
        ui: &mut Ui,
        left: f32,
        bar: Rect,
        muted: bool,
    ) -> (f32, Option<Action>) {
        let Some(standing) = self.git_standing() else {
            return (left, None);
        };
        let slash = parts::plain(ui, "/", text::HEADING, pal().muted.gamma_multiply(0.6));
        parts::paint_text(ui, &slash, left + 4.0, bar.center().y);
        let left = left + 4.0 + slash.size().x + 4.0;
        let (strip, label) = strip(ui, &standing, muted);
        let width = PADDING.0 + strip.width() + PADDING.1;
        let rect = super::control_at(left, width, bar);
        let response = press(ui, rect, "title-branch", &label);
        let description = description(&standing);
        parts::describe(ui, &response, &description);
        let stopped = matches!(standing, Standing::Stopped { .. });
        if stopped {
            let fill = pal().chrome.lerp_to_gamma(pal().amber, 0.14);
            ui.painter().rect_filled(rect, radius::CONTROL, fill);
        }
        let open = menu_list::is_open(&response);
        quiet(ui, &response, open);
        strip.paint(ui, rect.left() + PADDING.0, rect.center().y);
        parts::inner_ring(ui, &response, radius::CONTROL);
        if !open {
            let hint = format!("{label}\n{description}");
            response.clone().on_hover_text(hint.trim_end());
        }
        let anchor = Rect::from_min_max(rect.min, pos2(rect.right(), bar.bottom()));
        let popup = Popup::default_response_id(&response);
        let action = menu_list::popup(
            &response,
            (anchor, Side::Left),
            MENU_WIDTH,
            // Typing in the filter does not close it, and a choice does.
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| self.branch_menu(ui, &standing, response.clicked()),
        )
        .flatten();
        if action.is_some() {
            Popup::close_id(ui.ctx(), popup);
        }
        (rect.right(), action)
    }

    fn branch_menu(&self, ui: &mut Ui, standing: &Standing, opened: bool) -> Option<Action> {
        let mut action = match standing {
            Standing::Branch { name, .. } => {
                let action = self.branch_state(ui, name.as_deref(), standing);
                menu::separator(ui);
                self.branch_choices(ui, opened).or(action)
            }
            Standing::Stopped {
                operation,
                step,
                conflicts,
            } => {
                let title = stopped_text(*operation, *step);
                let below = conflicts_text(*conflicts)
                    .unwrap_or_else(|| t!("titlebar.branch.settled").into_owned());
                let show = t!("titlebar.branch.show");
                let row = Row::new(&title)
                    .lead(Part::Icon(MenuIcon::Warning, pal().amber))
                    .strong()
                    .below(&below)
                    .link(&show);
                row.show(ui).1.map(|_| Action::ShowChanges)
            }
        };
        menu::separator(ui);
        if matches!(standing, Standing::Branch { .. }) {
            let new = t!("titlebar.branch.new");
            if Row::new(&new).icon(MenuIcon::Plus).show(ui).1.is_some() {
                action = Some(Action::NewBranch);
            }
            let manage = t!("git.branches.manage");
            if Row::new(&manage).icon(MenuIcon::List).show(ui).1.is_some() {
                action = Some(Action::ShowPanel(crate::Dock::Branches));
            }
            let now = self.preferences.git_pull;
            let title = t!("git.pull.strategy_now", strategy = now.label());
            menu::submenu(ui, menu::Item::new(title).icon(MenuIcon::ArrowDown), |ui| {
                for choice in PullStrategy::ALL {
                    if menu::choice(ui, now == choice, choice.label()).clicked() {
                        action = Some(Action::PullStrategy(choice));
                    }
                }
            });
        }
        let panel = t!("titlebar.branch.panel");
        let row = Row::new(&panel).icon(MenuIcon::OpenElsewhere);
        if row.show(ui).1.is_some() {
            action = Some(Action::ShowGit);
        }
        action
    }

    /// The branch, what waits to be pushed, pulled and committed.
    fn branch_state(
        &self,
        ui: &mut Ui,
        branch: Option<&str>,
        standing: &Standing,
    ) -> Option<Action> {
        let Standing::Branch { ahead, behind, .. } = standing else {
            return None;
        };
        let status = self.git.status.as_ref();
        let upstream = status.and_then(|status| status.upstream.as_deref());
        let detached = t!("git.detached_head");
        let follows = upstream.map_or_else(
            || t!("titlebar.branch.local_only").into_owned(),
            |upstream| t!("titlebar.branch.tracks", upstream = upstream).into_owned(),
        );
        let waits = (*ahead > 0).then(|| i18n::plural("titlebar.branch.to_push", *ahead));
        let mut row = Row::new(branch.unwrap_or(&detached))
            .lead(Part::Icon(MenuIcon::GitBranch, pal().accent))
            .strong()
            .below(&follows);
        if let Some(waits) = &waits {
            row = row.end(waits);
        }
        let mut action = row.show(ui).1.map(|_| Action::ShowGit);
        let busy = self.git.busy();
        ui.allocate_ui(vec2(ui.available_width(), 36.0), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.x = control::GAP;
                let width = (ui.available_width() - 6.0 - control::GAP) / 2.0;
                let counted = |text: std::borrow::Cow<'_, str>, count: usize| {
                    if count > 0 {
                        format!("{text} {count}")
                    } else {
                        text.into_owned()
                    }
                };
                let push = counted(t!("titlebar.branch.push"), *ahead);
                let push = if *ahead > 0 {
                    ActionButton::primary(push)
                } else {
                    ActionButton::secondary(push)
                };
                let push = push
                    .toolbar()
                    .icon(MenuIcon::ArrowUp)
                    .min_width(width)
                    .enabled(!busy && branch.is_some() && status.is_some());
                if ui.add(push).clicked() {
                    action = Some(Action::Push);
                }
                let pull = ActionButton::secondary(counted(t!("titlebar.branch.pull"), *behind))
                    .toolbar()
                    .icon(MenuIcon::ArrowDown)
                    .min_width(width)
                    .enabled(!busy && upstream.is_some());
                let pull = ui.add(pull);
                let pull = pull.on_disabled_hover_text(t!("git.pull.disabled"));
                if pull.clicked() {
                    action = Some(Action::Pull);
                }
            });
        });
        let changed = self.git.count();
        if changed > 0 {
            let files = i18n::plural("titlebar.branch.files", changed);
            let show = t!("titlebar.branch.show_changes");
            let row = Row::new(&files)
                .lead(Part::Dot(pal().amber, 7.0))
                .link(&show);
            if row.show(ui).1.is_some() {
                action = Some(Action::ShowChanges);
            }
        }
        action
    }

    /// The branches to switch to, with a filter. It is empty each time the menu opens.
    fn branch_choices(&self, ui: &mut Ui, opened: bool) -> Option<Action> {
        let id = egui::Id::unique("title-branch-filter");
        let mut filter = if opened {
            String::new()
        } else {
            ui.data(|data| data.get_temp::<String>(id))
                .unwrap_or_default()
        };
        let field = menu_list::filter(ui, &mut filter, &t!("git.branches.filter"));
        if opened {
            field.request_focus();
        }
        let branches = self.branches_matching(&filter);
        ui.data_mut(|data| data.insert_temp(id, filter));
        if branches.is_empty() {
            let none = if self.git.loaded {
                t!("git.branches.none")
            } else {
                t!("git.branches.loading")
            };
            ui.add_enabled_ui(false, |ui| Row::new(&none).show(ui));
            return None;
        }
        let mut action = None;
        ui.add_enabled_ui(!self.git.busy(), |ui| {
            egui::ScrollArea::vertical()
                .max_height(LIST_HEIGHT)
                .show(ui, |ui| {
                    let mut above = None;
                    for branch in branches {
                        if above != Some(branch.kind) {
                            above = Some(branch.kind);
                            let caption = if branch.kind == Kind::Local {
                                t!("titlebar.branch.local")
                            } else {
                                t!("titlebar.branch.remote")
                            };
                            menu::caption(ui, &caption);
                        }
                        let when = ago(branch.time);
                        let lead = if branch.current {
                            Part::Icon(MenuIcon::Check, pal().accent)
                        } else {
                            Part::Icon(MenuIcon::GitBranch, pal().muted)
                        };
                        let switch = t!("titlebar.branch.switch", branch = branch.name);
                        let mut row = Row::new(&branch.name)
                            .about((branch.kind == Kind::Local, &branch.name))
                            .lead(lead)
                            .end(&when)
                            .name(switch);
                        if branch.current {
                            row = row.strong();
                        }
                        if row.show(ui).1.is_some() && !branch.current {
                            action = Some(Action::Checkout(branch.name.clone(), branch.kind));
                        }
                    }
                });
        });
        action
    }
}
