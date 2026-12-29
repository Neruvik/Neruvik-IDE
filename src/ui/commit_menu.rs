//! The context menu of a commit in the history, as in the design: compare, rewrite, reset,
//! create a branch or tag, and export.

use crate::menu;
use egui::{RichText, Ui, vec2};

use super::menu_icons::{self, MenuIcon};
use super::tree_menu::{mark, separator, style_menu};
use crate::git::rewrite::Mode;
use crate::history::{Commit, CommitChoice};
use crate::pal;

/// The width of the rows; with the menu's frame, the 290 points of the design.
const WIDTH: f32 = 277.0;
/// The height of a row, as in the design.
const ROW: f32 = 29.0;

/// The commit a menu was opened on, and what the repository allows doing with it now.
pub(crate) struct Target<'a> {
    pub commit: &'a Commit,
    /// The checked-out branch contains the commit, so its history can be rewritten from it.
    pub on_branch: bool,
    /// A git command or a stopped rebase, merge, cherry-pick or revert is in the way.
    pub busy: bool,
}

impl Target<'_> {
    fn is_merge(&self) -> bool {
        self.commit.parents.len() > 1
    }

    /// Why the rewriting entries are off, when they are.
    fn why_not_rewrite(&self) -> Option<String> {
        if self.busy {
            Some(t!("history.menu.busy").into_owned())
        } else if !self.on_branch {
            Some(t!("history.menu.not_on_branch").into_owned())
        } else if self.is_merge() {
            Some(t!("history.menu.is_merge").into_owned())
        } else {
            None
        }
    }
}

struct Item<'a> {
    label: &'a str,
    icon: MenuIcon,
    danger: bool,
    /// `None` when the entry is available, otherwise what to tell the person.
    off: Option<String>,
    shortcut: Option<String>,
}

impl<'a> Item<'a> {
    fn new(label: &'a str, icon: MenuIcon) -> Self {
        Self {
            label,
            icon,
            danger: false,
            off: None,
            shortcut: None,
        }
    }

    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn unless(mut self, off: Option<String>) -> Self {
        self.off = off;
        self
    }

    fn keys(mut self, shortcut: String) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    fn show(self, ui: &mut Ui) -> bool {
        let enabled = self.off.is_none();
        let mut text = RichText::new(self.label);
        if self.danger {
            text = text.color(pal().error);
        }
        let mut button = menu::entry(text);
        if let Some(keys) = self.shortcut {
            button = button.shortcut_text(keys);
        }
        let response = ui.add_enabled(enabled, button);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, self.label));
        let response = match &self.off {
            Some(why) => response.on_disabled_hover_text(why),
            None => response,
        };
        if self.danger {
            let center = egui::pos2(response.rect.left() + 14.0, response.rect.center().y);
            let tint = if enabled {
                pal().error
            } else {
                pal().error.gamma_multiply(0.5)
            };
            menu_icons::paint(
                ui,
                egui::Rect::from_center_size(center, vec2(14.0, 14.0)),
                self.icon,
                tint,
            );
        } else {
            mark(ui, &response, Some(self.icon), enabled);
        }
        let clicked = response.clicked();
        if clicked {
            ui.close();
        }
        clicked
    }
}

/// The shortcut that copies the hash while the menu is open.
fn copy_keys(ui: &Ui) -> String {
    ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(
        egui::Modifiers::COMMAND,
        egui::Key::C,
    ))
}

fn copy_pressed(ui: &Ui) -> bool {
    ui.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy))
    })
}

fn header(ui: &mut Ui, commit: &Commit) {
    let short = commit.hash.get(..7).unwrap_or(&commit.hash);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(
            RichText::new(short)
                .monospace()
                .size(11.5)
                .color(pal().accent),
        );
        ui.add(
            egui::Label::new(RichText::new(&commit.subject).size(11.5).color(pal().muted))
                .truncate(),
        );
    });
    ui.add_space(4.0);
}

/// Draw the menu of a commit and return what the person chose.
pub(crate) fn commit_menu(ui: &mut Ui, target: &Target<'_>) -> Option<(String, CommitChoice)> {
    style_menu(ui, WIDTH);
    ui.spacing_mut().interact_size.y = ROW;
    header(ui, target.commit);
    let mut choice = None;
    let mut pick = |on: bool, item: CommitChoice| {
        if on {
            choice = Some(item);
        }
    };
    let busy = target.busy.then(|| t!("history.menu.busy").into_owned());
    let rewrite = target.why_not_rewrite();
    pick(
        Item::new(&t!("git.compare.menu.work"), MenuIcon::GitCompare).show(ui),
        CommitChoice::Work,
    );
    pick(
        Item::new(&t!("git.compare.menu.head"), MenuIcon::GitCompareArrows).show(ui),
        CommitChoice::Head,
    );
    pick(
        Item::new(&t!("git.compare.menu.commit"), MenuIcon::GitCommit).show(ui),
        CommitChoice::Another,
    );
    separator(ui);
    pick(
        Item::new(&t!("history.menu.cherry_pick"), MenuIcon::GitCommit)
            .unless(busy.clone())
            .show(ui),
        CommitChoice::CherryPick,
    );
    pick(
        Item::new(&t!("history.menu.revert"), MenuIcon::Undo)
            .unless(busy.clone())
            .show(ui),
        CommitChoice::Revert,
    );
    let first = target.commit.parents.is_empty();
    let squash_off = rewrite
        .clone()
        .or_else(|| first.then(|| t!("history.menu.no_previous").into_owned()));
    pick(
        Item::new(&t!("history.menu.squash"), MenuIcon::Squash)
            .unless(squash_off)
            .show(ui),
        CommitChoice::Squash,
    );
    pick(
        Item::new(&t!("history.menu.reword"), MenuIcon::Pencil)
            .unless(rewrite.clone())
            .show(ui),
        CommitChoice::Reword,
    );
    pick(
        Item::new(&t!("history.menu.rebase"), MenuIcon::GitRebase)
            .unless(rewrite.clone())
            .show(ui),
        CommitChoice::Rebase,
    );
    pick(
        Item::new(&t!("history.menu.drop"), MenuIcon::Trash)
            .danger()
            .unless(rewrite)
            .show(ui),
        CommitChoice::Drop,
    );
    separator(ui);
    reset_submenu(ui, busy.as_deref(), &mut choice);
    let mut pick = |on: bool, item: CommitChoice| {
        if on {
            choice = Some(item);
        }
    };
    pick(
        Item::new(&t!("history.menu.branch"), MenuIcon::GitBranchPlus)
            .unless(busy.clone())
            .show(ui),
        CommitChoice::Branch,
    );
    pick(
        Item::new(&t!("history.menu.tag"), MenuIcon::Tag).show(ui),
        CommitChoice::Tag,
    );
    separator(ui);
    pick(
        Item::new(&t!("git.export.commit_save"), MenuIcon::FileDiff).show(ui),
        CommitChoice::SavePatch,
    );
    pick(
        Item::new(&t!("git.export.commit_copy"), MenuIcon::ClipboardCopy).show(ui),
        CommitChoice::CopyPatch,
    );
    let keys = copy_keys(ui);
    let by_keys = copy_pressed(ui);
    pick(
        Item::new(&t!("git.compare.menu.copy_hash"), MenuIcon::Copy)
            .keys(keys)
            .show(ui)
            || by_keys,
        CommitChoice::CopyHash,
    );
    if by_keys {
        ui.close();
    }
    choice.map(|choice| (target.commit.hash.clone(), choice))
}

fn reset_submenu(ui: &mut Ui, busy: Option<&str>, choice: &mut Option<CommitChoice>) {
    let enabled = busy.is_none();
    let label = t!("history.menu.reset").into_owned();
    let response = ui.add_enabled_ui(enabled, |ui| {
        menu::submenu(ui, &label, |ui| {
            style_menu(ui, 270.0);
            ui.spacing_mut().interact_size.y = ROW;
            for (mode, text, icon) in [
                (Mode::Soft, t!("history.menu.reset_soft"), MenuIcon::Undo),
                (Mode::Mixed, t!("history.menu.reset_mixed"), MenuIcon::Undo),
                (Mode::Hard, t!("history.menu.reset_hard"), MenuIcon::Trash),
            ] {
                let item = Item::new(&text, icon);
                let item = if mode == Mode::Hard {
                    item.danger()
                } else {
                    item
                };
                if item.show(ui) {
                    *choice = Some(CommitChoice::Reset(mode));
                }
            }
        })
    });
    let menu = response.inner.response;
    mark(ui, &menu, Some(MenuIcon::Reset), enabled);
    if let Some(why) = busy {
        menu.on_disabled_hover_text(why);
    }
}
