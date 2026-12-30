//! The context menu of a commit in the history, as in the design: compare, rewrite, reset,
//! create a branch or tag, and export.

use crate::menu::{self, Item};
use crate::theme::text;
use egui::{RichText, Ui};
use std::borrow::Cow;

use super::menu_icons::MenuIcon;
use crate::git::rewrite::Mode;
use crate::history::{Commit, CommitChoice};
use crate::{pal, theme};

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
        ui.add_space(theme::menu::END);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(
            RichText::new(short)
                .monospace()
                .size(text::SMALL)
                .color(pal().accent),
        );
        ui.add(
            egui::Label::new(
                RichText::new(&commit.subject)
                    .size(text::SMALL)
                    .color(pal().muted),
            )
            .truncate(),
        );
    });
    ui.add_space(4.0);
}

/// Draw the menu of a commit and return what the person chose.
pub(crate) fn commit_menu(ui: &mut Ui, target: &Target<'_>) -> Option<(String, CommitChoice)> {
    // A long message ends with "…" and does not make the menu wider.
    if ui.is_sizing_pass() {
        ui.set_max_width(theme::menu::WIDEST - 2.0 * theme::menu::INSET);
    }
    header(ui, target.commit);
    let mut choice = None;
    let mut entry = |ui: &mut Ui, label: Cow<'_, str>, icon, off: Option<String>, what| {
        if Item::new(label).icon(icon).unless(off).chosen(ui) {
            choice = Some(what);
        }
    };
    let busy = target.busy.then(|| t!("history.menu.busy").into_owned());
    let rewrite = target.why_not_rewrite();
    for (label, icon, what) in [
        (
            t!("git.compare.menu.work"),
            MenuIcon::GitCompare,
            CommitChoice::Work,
        ),
        (
            t!("git.compare.menu.head"),
            MenuIcon::GitCompareArrows,
            CommitChoice::Head,
        ),
        (
            t!("git.compare.menu.commit"),
            MenuIcon::GitCommit,
            CommitChoice::Another,
        ),
    ] {
        entry(ui, label, icon, None, what);
    }
    menu::separator(ui);
    let first = target.commit.parents.is_empty();
    let no_previous = first.then(|| t!("history.menu.no_previous").into_owned());
    for (label, icon, off, what) in [
        (
            t!("history.menu.cherry_pick"),
            MenuIcon::GitCommit,
            busy.clone(),
            CommitChoice::CherryPick,
        ),
        (
            t!("history.menu.revert"),
            MenuIcon::Undo,
            busy.clone(),
            CommitChoice::Revert,
        ),
        (
            t!("history.menu.squash"),
            MenuIcon::Squash,
            rewrite.clone().or(no_previous),
            CommitChoice::Squash,
        ),
        (
            t!("history.menu.reword"),
            MenuIcon::Pencil,
            rewrite.clone(),
            CommitChoice::Reword,
        ),
        (
            t!("history.menu.rebase"),
            MenuIcon::GitRebase,
            rewrite.clone(),
            CommitChoice::Rebase,
        ),
    ] {
        entry(ui, label, icon, off, what);
    }
    menu::separator(ui);
    let branch = t!("history.menu.branch");
    let icon = MenuIcon::GitBranchPlus;
    entry(ui, branch, icon, busy.clone(), CommitChoice::Branch);
    let tag = t!("history.menu.tag");
    entry(ui, tag, MenuIcon::Tag, None, CommitChoice::Tag);
    menu::separator(ui);
    choice = share(ui).or(choice);
    menu::separator(ui);
    choice = destroy(ui, busy, rewrite).or(choice);
    choice.map(|choice| (target.commit.hash.clone(), choice))
}

/// What takes the commit elsewhere.
fn share(ui: &mut Ui) -> Option<CommitChoice> {
    let mut choice = None;
    let save = Item::new(t!("git.export.commit_save")).icon(MenuIcon::FileDiff);
    if save.chosen(ui) {
        choice = Some(CommitChoice::SavePatch);
    }
    let copy = Item::new(t!("git.export.commit_copy")).icon(MenuIcon::ClipboardCopy);
    if copy.chosen(ui) {
        choice = Some(CommitChoice::CopyPatch);
    }
    let hash = Item::new(t!("git.compare.menu.copy_hash")).icon(MenuIcon::Copy);
    if hash.shortcut(copy_keys(ui)).chosen(ui) {
        choice = Some(CommitChoice::CopyHash);
    } else if copy_pressed(ui) {
        ui.close();
        choice = Some(CommitChoice::CopyHash);
    }
    choice
}

/// What loses commits or changes. Everything here asks first.
fn destroy(ui: &mut Ui, busy: Option<String>, rewrite: Option<String>) -> Option<CommitChoice> {
    let mut choice = None;
    reset_submenu(ui, busy, &mut choice);
    let drop = Item::new(t!("history.menu.drop")).icon(MenuIcon::Trash);
    if drop.danger().unless(rewrite).chosen(ui) {
        choice = Some(CommitChoice::Drop);
    }
    choice
}

fn reset_submenu(ui: &mut Ui, busy: Option<String>, choice: &mut Option<CommitChoice>) {
    let reset = Item::new(t!("history.menu.reset"))
        .icon(MenuIcon::Reset)
        .unless(busy);
    menu::submenu(ui, reset, |ui| {
        for (mode, text) in [
            (Mode::Soft, t!("history.menu.reset_soft")),
            (Mode::Mixed, t!("history.menu.reset_mixed")),
        ] {
            if Item::new(text).icon(MenuIcon::Undo).chosen(ui) {
                *choice = Some(CommitChoice::Reset(mode));
            }
        }
        menu::separator(ui);
        let hard = Item::new(t!("history.menu.reset_hard")).icon(MenuIcon::Trash);
        if hard.danger().chosen(ui) {
            *choice = Some(CommitChoice::Reset(Mode::Hard));
        }
    });
}
