//! The tabs of open files: loading, selecting, moving and closing them.

use super::document::{FileText, invalid};
use crate::encoding::Encoding;
use crate::{
    App, Closing, Document, Location, MAX_FILE, Operation, language, large_file, open_problem,
};
use large_file::Opened;
use std::{fs, io, path::Path};

/// Reads the file of an open tab again. `expected` is the encoding it had before.
///
/// # Errors
///
/// Fails when the file cannot be read, is too large, or is not text.
pub(crate) fn read_document(
    full: &Path,
    metadata: &fs::Metadata,
    expected: Encoding,
) -> io::Result<FileText> {
    if !metadata.is_file() {
        return Err(io::Error::other(t!("app.error.not_a_file")));
    }
    if metadata.len() > MAX_FILE {
        return Err(invalid(open_problem::Kind::TooLarge));
    }
    FileText::from_disk_like(fs::read(full)?, expected).map_err(invalid)
}

impl App {
    pub(crate) fn load_tab(&mut self, path: &Path) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        let mut seen_size = None;
        let result = (|| -> io::Result<_> {
            let full = dunce::canonicalize(workspace.root().join(path))?;
            // An absolute path from outside the project opens as an external tab; a
            // project path that leads outside it (`..`, a symlink) is refused.
            let relative = match full.strip_prefix(workspace.root()) {
                Ok(relative) => relative.to_path_buf(),
                Err(_) if path.is_absolute() => full.clone(),
                Err(_) => return Err(io::Error::other(t!("app.error.outside_project"))),
            };
            if let Some(index) = self.tabs.iter().position(|tab| tab.relative == relative) {
                return Ok(index);
            }
            let metadata = full.metadata()?;
            seen_size = Some(metadata.len());
            if let Some(kind) = open_problem::Kind::by_name(&full) {
                return Err(invalid(kind));
            }
            let document = match large_file::open(&full, &metadata)? {
                Opened::Text(file) => Document::new(relative, file),
                Opened::Large => Document::large(relative),
            };
            let index = self.tabs.len();
            self.tabs.push(document);
            Ok(index)
        })();
        match result {
            Ok(index) => {
                self.select(index);
                self.close_excess_tabs();
                true
            }
            Err(error) => {
                self.status = format!("{} · {error}", path.display());
                self.last_problem =
                    open_problem::Kind::of_error(&error).map(|kind| open_problem::OpenProblem {
                        path: path.to_path_buf(),
                        kind,
                        size: seen_size,
                    });
                false
            }
        }
    }

    /// Brings a tab to the front of the pane with the focus.
    pub(crate) fn select(&mut self, index: usize) {
        self.sync_panes();
        if let Some(tab) = self.tabs.get(index) {
            // A tool that is shown apart from the files stays in front.
            let elsewhere = self
                .tool_focused()
                .and_then(|_| self.panes.home(&tab.relative))
                .filter(|pane| *pane != self.panes.focused());
            if let Some(pane) = elsewhere {
                self.panes.focus(pane);
            }
            self.panes.show(&tab.relative);
        }
        self.open_problem = None;
        if self.tool_focused().is_some() {
            self.tool = None;
        }
        self.view_clock += 1;
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.viewed = self.view_clock;
        }
        if self.active != Some(index) {
            self.activate(index);
            self.focus_editor = true;
        }
    }

    /// Closes the tabs over the limit, the one switched to longest ago first. Tabs with
    /// unsaved changes and the tab in front of each pane stay, so nothing is lost.
    fn close_excess_tabs(&mut self) {
        if self.closing != Closing::No {
            return;
        }
        while self.tabs.len() > self.preferences.max_tabs {
            let oldest = self
                .tabs
                .iter()
                .enumerate()
                .filter(|&(index, tab)| {
                    self.active != Some(index)
                        && !self.panes.shows(&tab.relative)
                        && !tab.dirty()
                        && !tab.saving()
                        && tab.pending_save.is_none()
                        && tab.outside.is_none()
                })
                .min_by_key(|(_, tab)| tab.viewed)
                .map(|(index, _)| index);
            let Some(index) = oldest else { break };
            self.remove_file_tab(index);
        }
    }

    /// Moves a file tab to `to`, keeping the same tab in front.
    pub(crate) fn move_tab(&mut self, from: usize, to: usize) {
        if self.closing != Closing::No || from == to || from >= self.tabs.len() {
            return;
        }
        let to = to.min(self.tabs.len() - 1);
        let front = self.active.map(|active| self.tabs[active].relative.clone());
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = front.and_then(|path| self.tabs.iter().position(|tab| tab.relative == path));
        self.persist_session();
    }

    /// Open a file the user asked for. A message left by an earlier open goes, unlike
    /// when many tabs are restored at once, where every failure is reported.
    pub(crate) fn open_tab(&mut self, path: &Path) {
        self.last_problem = None;
        if self.load_tab(path) {
            self.status.clear();
            self.open_problem = None;
            self.persist_session();
        } else if let Some(problem) = self.last_problem.take() {
            // Say so where the file would have opened, not only in the status bar.
            self.tool = None;
            self.open_problem = Some(problem);
        }
    }

    /// Closes a tab of the pane with the focus. A file that another pane has too stays
    /// open there.
    pub(crate) fn close_tab(&mut self, index: usize) {
        self.sync_panes();
        let pane = self.panes.focused();
        if self.closing == Closing::No && self.panes.elsewhere(pane, &self.tabs[index].relative) {
            self.leave_pane(pane, index);
            return;
        }
        self.close_files(index..index + 1);
    }

    pub(crate) fn close_files(&mut self, range: std::ops::Range<usize>) {
        if self.closing != Closing::No {
            return;
        }
        let tabs = &self.tabs[range.clone()];
        if tabs
            .iter()
            .any(|tab| tab.saving() || tab.pending_save.is_some())
        {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if let Some(first) = tabs.iter().position(Document::dirty) {
            self.closing = Closing::Files {
                start: range.start,
                revisions: tabs
                    .iter()
                    .map(|tab| (tab.relative.clone(), tab.changes))
                    .collect(),
            };
            // Ask about it where it is, and not in a new tab of another pane.
            let index = range.start + first;
            if let Some(pane) = self.panes.home(&self.tabs[index].relative) {
                self.focus_pane(pane);
            }
            self.select(index);
            return;
        }
        self.remove_files(range);
    }

    pub(crate) fn confirm_file_close(&mut self) {
        let Closing::Files { start, revisions } = &self.closing else {
            return;
        };
        let range = *start..*start + revisions.len();
        let unchanged = self.tabs.get(range.clone()).is_some_and(|tabs| {
            tabs.iter().zip(revisions).all(|(tab, (path, changes))| {
                tab.relative == *path
                    && tab.changes == *changes
                    && !tab.saving()
                    && tab.pending_save.is_none()
            })
        });
        self.closing = Closing::No;
        if unchanged {
            self.remove_files(range);
        } else {
            self.status = t!("editor.tab.close_changed").into_owned();
        }
    }

    pub(crate) fn remove_files(&mut self, range: std::ops::Range<usize>) {
        for index in range.rev() {
            self.remove_file_tab(index);
        }
        self.reset_suggestions();
        self.persist_session();
    }

    pub(crate) fn remove_file_tab(&mut self, index: usize) {
        self.sync_panes();
        let front = self.active == Some(index);
        let keys = front
            .then(|| self.editor_view().map(|view| view.carets.keys()))
            .flatten();
        self.leave_all_panes(index);
        let tab = self.tabs.remove(index);
        self.extensions.close(&tab.relative);
        // Its folding ranges would come for a text a tab opened again may not have.
        self.requests.retain(|request| {
            request.operation != Operation::FoldingRange || request.path != tab.relative
        });
        self.close_in_server(&tab.relative);
        self.active = self.active.and_then(|active| {
            if front {
                self.panes.front().and_then(|path| self.tab_of(path))
            } else if active > index {
                Some(active - 1)
            } else {
                Some(active)
            }
        });
        if let (Some(keys), Some(view)) = (keys, self.editor_view_mut()) {
            view.carets.take_keys(keys);
        }
    }

    /// Tells the language server that a file is not edited here any more.
    pub(crate) fn close_in_server(&mut self, relative: &Path) {
        if let Some(workspace) = &self.workspace
            && let Some((_, cmd)) = language::server(relative)
        {
            let key = self.server_key(relative, cmd[0]);
            if let Some(client) = self.clients.get_mut(&key) {
                let _ = client.close(&workspace.root().join(relative));
            }
        }
    }

    /// Whether the file in front can be changed. Says so when it cannot.
    pub(crate) fn can_edit(&mut self) -> bool {
        let editable = self.active.is_none_or(|index| self.tabs[index].editable());
        if !editable {
            self.status = t!("large_file.status.read_only").into_owned();
        }
        editable
    }

    pub(crate) fn revert(&mut self) {
        if let (Some(workspace), Some(index)) = (&self.workspace, self.active) {
            let tab = &mut self.tabs[index];
            if tab.saving() {
                self.status = t!("app.status.saving").into_owned();
                return;
            }
            if let Err(error) = tab.reload(&workspace.root().join(&tab.relative)) {
                self.status = error.to_string();
            }
        }
        self.reset_suggestions();
    }

    pub(crate) fn navigate(&mut self, location: &Location) {
        if let Ok(path) = location.uri.to_file_path() {
            self.open_at(&path, location.range.start);
        }
    }

    pub(crate) fn open_at(&mut self, path: &Path, position: language::Position) {
        self.open_at_selection(path, position, 0);
    }

    pub(crate) fn open_at_selection(
        &mut self,
        path: &Path,
        position: language::Position,
        length: usize,
    ) {
        let here = self.here();
        if self.load_tab(path) {
            self.status.clear();
            if let Some(here) = here {
                if self.back.last() != Some(&here) {
                    self.back.push(here);
                    if self.back.len() > 100 {
                        self.back.remove(0);
                    }
                }
                self.forward.clear();
            }
            self.persist_session();
            if let Some(index) = self.active {
                let tab = &mut self.tabs[index];
                if let Some(large) = &mut tab.large {
                    large.select(position, length);
                } else {
                    let start = language::offset(&tab.text, position);
                    tab.queue_jump(start..start + length);
                }
            }
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Context;
    use std::path::PathBuf;

    #[test]
    fn a_dropped_file_from_outside_stays_out_of_the_project() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        let outside = temp.path().join("notes.md");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        fs::write(&outside, "# notes\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);

        editor.open_tab(&dunce::canonicalize(&outside)?);
        editor.open_tab(&dunce::canonicalize(root.join("main.rs"))?);
        assert!(editor.tabs[0].external());
        assert_eq!(editor.tabs[1].relative, PathBuf::from("main.rs"));
        editor.select(0);
        editor.tabs[0].text.push_str("edited\n");
        editor.save(&ctx);
        assert_eq!(fs::read_to_string(&outside)?, "# notes\nedited\n");
        assert!(!root.join("notes.md").exists());

        editor.open_project(&root, &ctx);
        assert_eq!(editor.tabs.len(), 1);
        assert_eq!(editor.tabs[0].relative, PathBuf::from("main.rs"));
        Ok(())
    }
}
