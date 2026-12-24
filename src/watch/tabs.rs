//! Open files that changed, moved or went away outside the editor.

use super::skipped;
use crate::app::document::FileText;
use crate::app::tabs::read_document;
use crate::encoding::Encoding;
use crate::open_problem::Kind;
use crate::ui::editor::{replace_text, view_id};
use crate::{App, Context, Document, MAX_FILE, Workspace, git, tools};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// What happened to the file of a tab that the editor must not decide about on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outside {
    /// Another program wrote this, and the tab has unsaved changes.
    Changed(FileText),
    Deleted,
    /// The file is there but is nothing the editor can show, for this reason.
    Unreadable(String),
}

/// What is on disk at the path of a tab in this encoding.
fn read(full: &Path, encoding: Encoding) -> io::Result<FileText> {
    let metadata = fs::symlink_metadata(full)?;
    // As when it was opened: a link must not lead a tab out of the project.
    if dunce::canonicalize(full)? != full {
        return Err(io::Error::other(t!("app.error.outside_project")));
    }
    read_document(full, &metadata, encoding)
}

/// Creates the file again with its directories, without replacing one that came back.
fn create(root: &Path, relative: &Path, disk: &[u8]) -> io::Result<()> {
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
        .write_all(disk)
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
        let full = workspace.root().join(&tab.relative);
        if tab.large.is_some() {
            self.check_large_tab(index, &full);
            return;
        }
        match read(&full, tab.format.encoding) {
            // Also what the editor wrote itself.
            Ok(file) if file.disk == tab.disk => tab.outside = None,
            Ok(file) if !tab.dirty() || tab.text == file.text => {
                self.take_disk(index, file, ctx);
            }
            Ok(file) => tab.outside = Some(Outside::Changed(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tab.outside = Some(Outside::Deleted);
            }
            // It grew: what was written here stays, anything else is shown for reading.
            Err(error) if Kind::of_error(&error) == Some(Kind::TooLarge) && !tab.dirty() => {
                if fs::read(&full).is_ok_and(|disk| disk == tab.disk) {
                    tab.outside = None;
                    return;
                }
                tab.make_large();
                let relative = tab.relative.clone();
                self.close_in_server(&relative);
                if self.active == Some(index) {
                    self.reset_suggestions();
                }
            }
            Err(error) => tab.outside = Some(Outside::Unreadable(error.to_string())),
        }
    }

    /// Compares a file that is only shown with the disk. One that is small enough now can be
    /// edited.
    fn check_large_tab(&mut self, index: usize, full: &Path) {
        let tab = &mut self.tabs[index];
        let Some(large) = &mut tab.large else {
            return;
        };
        tab.outside = None;
        // As in `read`: a link must not lead a tab out of the project.
        let metadata = dunce::canonicalize(full).and_then(|real| {
            if real == full {
                real.metadata()
            } else {
                Err(io::Error::other(t!("app.error.outside_project")))
            }
        });
        match metadata {
            Ok(metadata) if metadata.len() <= MAX_FILE => match read(full, tab.format.encoding) {
                Ok(file) => {
                    tab.large = None;
                    tab.set_disk_text(file);
                }
                Err(error) => tab.outside = Some(Outside::Unreadable(error.to_string())),
            },
            Ok(metadata) if large.changed(&metadata) => large.reload(),
            Ok(_) => {}
            Err(error) => tab.outside = Some(Outside::Unreadable(error.to_string())),
        }
    }

    fn take_disk(&mut self, index: usize, file: FileText, ctx: &Context) {
        let row_height = self.preferences.row_height();
        let root = self.workspace.as_ref().map(Workspace::root);
        let tab = &mut self.tabs[index];
        replace_text(ctx, view_id(root, tab), tab, file, row_height);
        if self.active == Some(index) {
            self.reset_suggestions();
        }
    }

    /// Drops the unsaved changes for what is on disk. Undo brings them back.
    pub(super) fn reload_outside(&mut self, index: usize, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &mut self.tabs[index];
        if let Some(large) = &mut tab.large {
            large.reload();
            tab.outside = None;
            return;
        }
        let full = workspace.root().join(&tab.relative);
        match read(&full, tab.format.encoding) {
            Ok(file) => self.take_disk(index, file, ctx),
            Err(error) => {
                self.status = format!("{} · {error}", crate::name(&self.tabs[index].relative));
                self.check_tab(index, ctx);
            }
        }
    }

    /// Goes on with the text of the tab: the next save replaces what the other program wrote,
    /// unless that changes once more.
    pub(crate) fn keep_mine(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        if let Some(Outside::Changed(file)) = tab.outside.take() {
            let format = tab.format;
            tab.set_disk_baseline(FileText { format, ..file });
        }
    }

    /// Shows what the other program wrote beside the text of the tab.
    pub(super) fn compare_outside(&mut self, index: usize) {
        let tab = &self.tabs[index];
        if let Some(Outside::Changed(file)) = &tab.outside {
            let title = t!("watch.diff_title", name = crate::name(&tab.relative));
            let diff = git::texts_diff(&tab.relative, &title, &file.text, &tab.text);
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
        let written = tab
            .format
            .encode(&tab.text)
            .map_err(io::Error::other)
            .and_then(|disk| create(workspace.root(), &tab.relative, &disk).map(|()| disk));
        match written {
            Ok(disk) => {
                tab.set_disk_baseline(FileText {
                    text: tab.text.clone(),
                    disk,
                    format: tab.format,
                });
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
