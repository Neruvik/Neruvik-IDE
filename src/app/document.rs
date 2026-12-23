//! An open document: its caret, its text on disk and its line endings.

use crate::{Document, PendingJump, autosave, language, ui, undo};
use std::{
    cell::Cell,
    fs, io,
    path::{Path, PathBuf},
};

impl Document {
    /// A file as it was read: `text` is `disk` with `\n` line endings.
    pub(crate) fn new(relative: PathBuf, text: String, disk: String, crlf: bool) -> Self {
        Self {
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
            preview: None,
            auto_save: autosave::State::default(),
            pending_save: None,
            pending_write: None,
            server_edit_requires_save: false,
            outside: None,
        }
    }

    /// A version of a file that is only shown, such as the committed one.
    pub(crate) fn reading(relative: &Path, text: &str) -> Self {
        Self::new(
            relative.to_path_buf(),
            text.to_owned(),
            String::new(),
            false,
        )
    }

    /// LSP coordinates in the real document, before projecting folded lines.
    pub(crate) fn cursor_position(&self) -> language::Position {
        if let Some((revision, cursor, position)) = self.cached_position.get()
            && revision == self.changes
            && cursor == self.view.cursor
        {
            return position;
        }
        let position = language::position(&self.text, self.view.cursor);
        self.cached_position
            .set(Some((self.changes, self.view.cursor, position)));
        position
    }

    /// Moving the caret does not change the line count.
    pub(crate) fn line_count(&self) -> usize {
        if let Some((revision, count)) = self.cached_line_count.get()
            && revision == self.changes
        {
            return count;
        }
        let count = self.text.bytes().filter(|b| *b == b'\n').count() + 1;
        self.cached_line_count.set(Some((self.changes, count)));
        count
    }

    pub(crate) fn jump_to(&mut self, cursor: usize) {
        self.queue_jump(cursor..cursor);
    }

    pub(crate) fn queue_jump(&mut self, range: std::ops::Range<usize>) {
        self.pending_jump = Some(PendingJump {
            range,
            revision: self.changes,
        });
    }

    pub(crate) fn pending_destination(&self) -> Option<&std::ops::Range<usize>> {
        self.pending_jump
            .as_ref()
            .filter(|jump| jump.revision == self.changes)
            .map(|jump| &jump.range)
    }

    /// A file from outside the project, opened by dropping it on the window: it stays
    /// out of the session and gets no language server.
    pub(crate) fn external(&self) -> bool {
        self.relative.is_absolute()
    }

    pub(crate) fn dirty(&self) -> bool {
        self.text != self.saved
    }

    pub(crate) fn saving(&self) -> bool {
        self.pending_write.is_some()
    }

    pub(crate) fn on_disk(&self, text: &str) -> String {
        with_line_endings(text, self.crlf)
    }

    /// Update the editor and its disk snapshot after a successful reload or edit.
    pub(crate) fn set_disk_text(&mut self, text: String, crlf: bool, disk: String) {
        if let Some(jump) = self
            .pending_jump
            .as_mut()
            .filter(|jump| jump.revision == self.changes && self.text == text)
        {
            jump.revision += 1;
        }
        self.text.clone_from(&text);
        self.set_disk_baseline(text, crlf, disk);
        self.server_edit_requires_save = false;
        self.changes += 1;
        self.formatted_cursor = None;
        self.view.highlight = None;
    }

    pub(crate) fn set_disk_baseline(&mut self, text: String, crlf: bool, disk: String) {
        self.saved = text;
        self.disk = disk;
        self.disk_generation += 1;
        self.outside = None;
        self.crlf = crlf;
    }

    pub(crate) fn reload(&mut self, path: &Path) -> io::Result<()> {
        if let Some(write) = &mut self.pending_write {
            write.reload_revision = Some(self.changes);
            return Ok(());
        }
        let disk = fs::read_to_string(path)?;
        let (text, crlf) = split_line_endings(disk.clone());
        self.set_disk_text(text, crlf, disk);
        Ok(())
    }
}

/// `text` as it goes to disk: with `crlf`, every line ends in `\r\n`, including lines
/// that already had one, such as text pasted from elsewhere.
pub(crate) fn with_line_endings(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

pub(crate) fn read_text(path: &Path) -> io::Result<(String, bool)> {
    Ok(split_line_endings(fs::read_to_string(path)?))
}

/// Text as read from disk, with `\r\n` turned into `\n` when every line ends that
/// way, and whether it did.
pub(crate) fn split_line_endings(text: String) -> (String, bool) {
    let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
    if crlf {
        (text.replace("\r\n", "\n"), true)
    } else {
        (text, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;
    use egui::Context;
    #[cfg(unix)]
    use std::path::PathBuf;

    #[test]
    fn saving_keeps_the_file_line_endings() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("windows.php"), "<?php\r\necho 1;\r\n")?;
        fs::write(root.join("mixed.txt"), "a\r\nb\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);

        editor.open_tab(Path::new("windows.php"));
        assert!(editor.tabs[0].crlf);
        assert_eq!(editor.tabs[0].text, "<?php\necho 1;\n");
        editor.tabs[0].text = "<?php\necho 1;\r\necho 2;\n".into();
        editor.save(&ctx);
        assert_eq!(
            fs::read_to_string(root.join("windows.php"))?,
            "<?php\r\necho 1;\r\necho 2;\r\n"
        );
        assert!(!editor.tabs[0].dirty());

        editor.open_tab(Path::new("mixed.txt"));
        assert!(!editor.tabs[1].crlf);
        editor.tabs[1].text.push_str("c\n");
        editor.save(&ctx);
        assert_eq!(fs::read_to_string(root.join("mixed.txt"))?, "a\r\nb\nc\n");
        Ok(())
    }

    #[test]
    fn a_project_file_with_doubled_carriage_returns_can_still_be_saved() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        // As the old pasted-CRLF bug left files.
        fs::write(root.join("notes.txt"), "a\r\r\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("notes.txt"));

        editor.tabs[0].text.push_str("b\n");
        editor.save(&ctx);
        assert!(!editor.tabs[0].dirty(), "{}", editor.status);
        assert_eq!(fs::read_to_string(root.join("notes.txt"))?, "a\r\nb\r\n");

        editor.tabs[0].text.push_str("c\n");
        editor.save(&ctx);
        assert!(!editor.tabs[0].dirty(), "{}", editor.status);
        assert_eq!(
            fs::read_to_string(root.join("notes.txt"))?,
            "a\r\nb\r\nc\r\n"
        );

        // An external change can restore the old line endings without changing the text.
        fs::write(root.join("notes.txt"), "a\r\r\nb\r\nc\r\n")?;
        editor.tabs[0].text.push_str("d\n");
        editor.tabs[0].changes += 1;
        editor.save_automatically(0, &ctx);
        crate::save::wait_for_writes(&mut editor, &ctx);
        assert!(editor.tabs[0].dirty());
        assert_eq!(
            fs::read_to_string(root.join("notes.txt"))?,
            "a\r\r\nb\r\nc\r\n"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_open_their_target_and_save_into_it() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(root.join("docs"))?;
        fs::write(root.join("docs/real.txt"), "one\n")?;
        fs::write(temp.path().join("other.txt"), "outside\n")?;
        std::os::unix::fs::symlink("docs/real.txt", root.join("link.txt"))?;
        std::os::unix::fs::symlink("../other.txt", root.join("outside.txt"))?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);

        editor.open_tab(Path::new("outside.txt"));
        assert!(editor.tabs.is_empty());
        assert!(editor.status.contains("outside the project"));

        editor.open_tab(Path::new("link.txt"));
        assert_eq!(editor.tabs[0].relative, PathBuf::from("docs/real.txt"));
        assert!(editor.status.is_empty(), "{}", editor.status);
        editor.tabs[0].text.push_str("two\n");
        editor.save(&ctx);
        assert!(!editor.tabs[0].dirty());
        assert_eq!(
            fs::read_to_string(root.join("docs/real.txt"))?,
            "one\ntwo\n"
        );
        assert!(fs::symlink_metadata(root.join("link.txt"))?.is_symlink());
        Ok(())
    }
}
