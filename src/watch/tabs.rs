//! Open files that changed, moved or went away outside the editor.

use super::skipped;
use crate::app::tabs::read_document;
use crate::ui::editor::{replace_text, view_id};
use crate::{App, Context, Document, Workspace, git, tools};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// What happened to the file of a tab that the editor must not decide about on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outside {
    /// Another program wrote this, and the tab has unsaved changes.
    Changed(String),
    Deleted,
    /// The file is there but is nothing the editor can show, for this reason.
    Unreadable(String),
}

/// What is on disk at the path of a tab.
fn read(full: &Path) -> io::Result<(String, String, bool)> {
    let metadata = fs::symlink_metadata(full)?;
    // As when it was opened: a link must not lead a tab out of the project.
    if dunce::canonicalize(full)? != full {
        return Err(io::Error::other(t!("app.error.outside_project")));
    }
    read_document(full, &metadata)
}

/// Creates the file again with its directories, without replacing one that came back.
fn create(root: &Path, relative: &Path, disk: &str) -> io::Result<()> {
    let full = root.join(relative);
    let parent = full
        .parent()
        .ok_or_else(|| io::Error::other(t!("workspace.no_parent")))?;
    let existing = parent.ancestors().find(|above| above.exists());
    if let Some(existing) = existing
        && dunce::canonicalize(existing)? != existing
    {
        return Err(io::Error::other(t!("app.error.outside_project")));
    }
    fs::create_dir_all(parent)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&full)?
        .write_all(disk.as_bytes())
}

fn busy(tab: &Document) -> bool {
    tab.saving() || tab.pending_save.is_some()
}

impl App {
    /// Moves the tabs of files that another program moved. A tab with unsaved changes stays,
    /// and says that its file is gone.
    pub(super) fn follow_moves(&mut self, moved: &[(PathBuf, PathBuf)]) {
        for (from, to) in moved {
            let Some(root) = self.workspace.as_ref().map(Workspace::root) else {
                return;
            };
            // A program that saves by moving the old file aside puts a new one in its place.
            if root.join(from).exists() || !root.join(to).exists() {
                continue;
            }
            let mut tabs = self
                .tabs
                .iter()
                .filter(|tab| tab.relative.starts_with(from))
                .peekable();
            if tabs.peek().is_some() && tabs.all(|tab| !tab.dirty() && !busy(tab)) {
                self.tree_state.follow(from, to);
                self.follow_move(from, to);
            }
        }
    }

    pub(super) fn check_all_tabs(&mut self, ctx: &Context) {
        self.check_tabs(ctx, |_| true);
    }

    /// Compares the watched open files that `wanted` picks with the disk.
    pub(super) fn check_tabs(&mut self, ctx: &Context, wanted: impl Fn(&Path) -> bool) {
        let Some(skipped) = self.workspace.as_ref().map(skipped) else {
            return;
        };
        for index in 0..self.tabs.len() {
            let path = &self.tabs[index].relative;
            if wanted(path) && !skipped.holds(path) {
                self.check_tab(index, ctx);
            }
        }
    }

    /// Compares a tab with its file: a tab without unsaved changes takes over what is there,
    /// any other keeps its text and asks.
    pub(crate) fn check_tab(&mut self, index: usize, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &mut self.tabs[index];
        if busy(tab) {
            self.watch.waiting.insert(tab.relative.clone());
            return;
        }
        match read(&workspace.root().join(&tab.relative)) {
            // Also what the editor wrote itself.
            Ok((_, disk, _)) if disk == tab.disk => tab.outside = None,
            Ok((text, disk, crlf)) if !tab.dirty() || tab.text == text => {
                self.take_disk(index, (text, crlf, disk), ctx);
            }
            Ok((_, disk, _)) => tab.outside = Some(Outside::Changed(disk)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tab.outside = Some(Outside::Deleted);
            }
            Err(error) => tab.outside = Some(Outside::Unreadable(error.to_string())),
        }
    }

    fn take_disk(&mut self, index: usize, disk: (String, bool, String), ctx: &Context) {
        let row_height = self.preferences.row_height();
        let root = self.workspace.as_ref().map(Workspace::root);
        let tab = &mut self.tabs[index];
        replace_text(ctx, view_id(root, tab), tab, disk, row_height);
        if self.active == Some(index) {
            self.reset_suggestions();
        }
    }

    /// Drops the unsaved changes for what is on disk. Undo brings them back.
    pub(super) fn reload_outside(&mut self, index: usize, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        match read(&workspace.root().join(&self.tabs[index].relative)) {
            Ok((text, disk, crlf)) => self.take_disk(index, (text, crlf, disk), ctx),
            Err(error) => {
                self.status = format!("{} · {error}", crate::name(&self.tabs[index].relative));
                self.check_tab(index, ctx);
            }
        }
    }

    /// Goes on with the text of the tab: the next save replaces what the other program wrote,
    /// unless that changes once more.
    pub(super) fn keep_mine(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        if let Some(Outside::Changed(disk)) = tab.outside.take() {
            let (text, _) = crate::split_line_endings(disk.clone());
            tab.set_disk_baseline(text, tab.crlf, disk);
        }
    }

    /// Shows what the other program wrote beside the text of the tab.
    pub(super) fn compare_outside(&mut self, index: usize) {
        let tab = &self.tabs[index];
        if let Some(Outside::Changed(disk)) = &tab.outside {
            let (disk, _) = crate::split_line_endings(disk.clone());
            let title = t!("watch.diff_title", name = crate::name(&tab.relative));
            let diff = git::texts_diff(&tab.relative, &title, &disk, &tab.text);
            self.set_diff(diff);
            self.show_tool(tools::Tool::Diff);
        }
    }

    /// Writes a deleted file again with the text of its tab.
    pub(crate) fn save_deleted(&mut self, index: usize, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &mut self.tabs[index];
        let disk = tab.on_disk(&tab.text);
        match create(workspace.root(), &tab.relative, &disk) {
            Ok(()) => {
                tab.set_disk_baseline(tab.text.clone(), tab.crlf, disk);
                self.status =
                    t!("app.status.saved", name = crate::name(&tab.relative)).into_owned();
                self.reload_project(ctx);
            }
            Err(error) => {
                self.status = format!("{} · {error}", crate::name(&tab.relative));
                self.check_tab(index, ctx);
            }
        }
    }
}
