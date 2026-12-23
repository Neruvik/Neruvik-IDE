//! The tabs of open files: loading, selecting, moving and closing them.

use crate::{
    App, Closing, Document, Location, MAX_FILE, Operation, autosave, language, open_problem,
    split_line_endings, ui, undo,
};
use std::{cell::Cell, fs, io, path::Path};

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
                return Err(io::Error::new(io::ErrorKind::InvalidData, kind));
            }
            if !metadata.is_file() {
                return Err(io::Error::other(t!("single.error.too_large")));
            }
            if metadata.len() > MAX_FILE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    open_problem::Kind::TooLarge,
                ));
            }
            let bytes = fs::read(&full)?;
            let disk = String::from_utf8(bytes).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    open_problem::Kind::of_bytes(error.as_bytes()),
                )
            })?;
            let (text, crlf) = split_line_endings(disk.clone());
            if text.contains('\0') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    open_problem::Kind::Binary,
                ));
            }
            let index = self.tabs.len();
            self.tabs.push(Document {
                relative,
                viewed: 0,
                text: text.clone(),
                saved: text,
                disk,
                disk_generation: 0,
                changes: 0,
                view: ui::editor::ViewState::default(),
                cached_position: Cell::default(),
                cached_line_count: Cell::default(),
                pending_jump: None,
                formatted_cursor: None,
                crlf,
                undo: undo::Undo::default(),
                auto_save: autosave::State::default(),
                pending_save: None,
                pending_write: None,
                server_edit_requires_save: false,
            });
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

    pub(crate) fn select(&mut self, index: usize) {
        self.open_problem = None;
        self.tool = None;
        self.view_clock += 1;
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.viewed = self.view_clock;
        }
        if self.active != Some(index) {
            self.active = Some(index);
            self.reset_suggestions();
            self.focus_editor = true;
        }
    }

    /// Closes the tabs over the limit, the one switched to longest ago first. Tabs with
    /// unsaved changes and the tab in front stay, so nothing is lost.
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
                        && !tab.dirty()
                        && !tab.saving()
                        && tab.pending_save.is_none()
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

    pub(crate) fn close_tab(&mut self, index: usize) {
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
            self.select(range.start + first);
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
        let tab = self.tabs.remove(index);
        self.extensions.close(&tab.relative);
        // Its folding ranges would come for a text a tab opened again may not have.
        self.requests.retain(|request| {
            request.operation != Operation::FoldingRange || request.path != tab.relative
        });
        if let Some(workspace) = &self.workspace
            && let Some((_, cmd)) = language::server(&tab.relative)
        {
            let key = self.server_key(&tab.relative, cmd[0]);
            if let Some(client) = self.clients.get_mut(&key) {
                let _ = client.close(&workspace.root().join(tab.relative));
            }
        }
        self.active = self.active.and_then(|active| {
            if self.tabs.is_empty() {
                None
            } else if active > index {
                Some(active - 1)
            } else {
                Some(active.min(self.tabs.len() - 1))
            }
        });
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
                let start = language::offset(&tab.text, position);
                tab.queue_jump(start..start + length);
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
