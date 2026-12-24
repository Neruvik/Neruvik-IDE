//! An open document: its caret, its text on disk and its line endings.

use crate::encoding::{self, EncodeError, Encoding};
use crate::large_file::LargeFile;
use crate::{Document, PendingJump, autosave, language, open_problem, ui, undo};
use std::{
    cell::Cell,
    fs, io,
    path::{Path, PathBuf},
};

/// How the text of a file is written to disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Format {
    /// Every line ends in `\r\n`.
    pub crlf: bool,
    pub encoding: Encoding,
}

impl Format {
    /// The bytes of a file with this text.
    ///
    /// # Errors
    ///
    /// Fails when the encoding lacks a character of the text.
    pub(crate) fn encode(self, text: &str) -> Result<Vec<u8>, EncodeError> {
        self.encoding.encode(&with_line_endings(text, self.crlf))
    }
}

/// A text file as it is on disk and as the editor shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileText {
    /// The text with `\n` line endings.
    pub text: String,
    pub disk: Vec<u8>,
    pub format: Format,
}

impl FileText {
    /// # Errors
    ///
    /// Says why the bytes are not text that the editor can show.
    pub(crate) fn from_disk(disk: Vec<u8>) -> Result<Self, open_problem::Kind> {
        let decoded = encoding::decode(&disk)?;
        Ok(Self::decoded(disk, decoded))
    }

    /// As [`Self::from_disk`], for a file whose encoding was known before it changed.
    ///
    /// # Errors
    ///
    /// Says why the bytes are not text that the editor can show.
    pub(crate) fn from_disk_like(
        disk: Vec<u8>,
        expected: Encoding,
    ) -> Result<Self, open_problem::Kind> {
        let decoded = encoding::decode_like(&disk, expected)?;
        Ok(Self::decoded(disk, decoded))
    }

    fn decoded(disk: Vec<u8>, (text, encoding): (String, Encoding)) -> Self {
        let (text, crlf) = split_line_endings(text);
        Self {
            text,
            disk,
            format: Format { crlf, encoding },
        }
    }

    /// # Errors
    ///
    /// Fails when the file cannot be read or is not text that the editor can show.
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        Self::from_disk(fs::read(path)?).map_err(invalid)
    }
}

/// The problem as the error of reading a file, for `open_problem::Kind::of_error`.
pub(crate) fn invalid(kind: open_problem::Kind) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, kind)
}

#[cfg(test)]
impl From<&str> for FileText {
    fn from(text: &str) -> Self {
        Self::from_disk(text.into()).expect("a text")
    }
}

impl Document {
    pub(crate) fn new(relative: PathBuf, file: FileText) -> Self {
        let FileText { text, disk, format } = file;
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
            format,
            undo: undo::Undo::default(),
            preview: None,
            auto_save: autosave::State::default(),
            pending_save: None,
            pending_write: None,
            server_edit_requires_save: false,
            large: None,
            outside: None,
        }
    }

    /// A file that is too large to edit.
    pub(crate) fn large(relative: PathBuf) -> Self {
        let mut document = Self::new(relative, FileText::default());
        document.large = Some(LargeFile::new());
        document
    }

    /// Lets go of the text of a file that became too large to edit.
    pub(crate) fn make_large(&mut self) {
        self.set_disk_text(FileText::default());
        self.undo = undo::Undo::default();
        self.view = ui::editor::ViewState::default();
        self.large = Some(LargeFile::new());
    }

    /// Whether commands may read and change the text. That of a large file is only shown.
    pub(crate) fn editable(&self) -> bool {
        self.large.is_none()
    }

    /// A version of a file that is only shown, such as the committed one.
    pub(crate) fn reading(relative: &Path, text: &str) -> Self {
        Self::new(
            relative.to_path_buf(),
            FileText {
                text: text.to_owned(),
                ..FileText::default()
            },
        )
    }

    /// LSP coordinates in the real document, before projecting folded lines.
    pub(crate) fn cursor_position(&self) -> language::Position {
        if let Some(large) = &self.large {
            return large.position();
        }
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
        if let Some(large) = &self.large {
            return large.line_count();
        }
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
        self.editable() && self.text != self.saved
    }

    pub(crate) fn saving(&self) -> bool {
        self.pending_write.is_some()
    }

    /// Update the editor and its disk snapshot after a successful reload or edit.
    pub(crate) fn set_disk_text(&mut self, file: FileText) {
        if let Some(large) = &mut self.large {
            large.reload();
            return;
        }
        if let Some(jump) = self
            .pending_jump
            .as_mut()
            .filter(|jump| jump.revision == self.changes && self.text == file.text)
        {
            jump.revision += 1;
        }
        self.text.clone_from(&file.text);
        self.set_disk_baseline(file);
        self.server_edit_requires_save = false;
        self.changes += 1;
        self.formatted_cursor = None;
        self.view.highlight = None;
    }

    pub(crate) fn set_disk_baseline(&mut self, file: FileText) {
        self.saved = file.text;
        self.disk = file.disk;
        self.disk_generation += 1;
        self.outside = None;
        self.format = file.format;
    }

    pub(crate) fn reload(&mut self, path: &Path) -> io::Result<()> {
        if let Some(write) = &mut self.pending_write {
            write.reload_revision = Some(self.changes);
            return Ok(());
        }
        if let Some(large) = &mut self.large {
            large.reload();
            return Ok(());
        }
        let file = FileText::from_disk_like(fs::read(path)?, self.format.encoding);
        self.set_disk_text(file.map_err(invalid)?);
        Ok(())
    }
}

/// `text` as it goes to disk: with `crlf`, every line ends in `\r\n`, including lines
/// that already had one, such as text pasted from elsewhere.
fn with_line_endings(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

/// Text as read from disk, with `\r\n` turned into `\n` when every line ends that
/// way, and whether it did.
fn split_line_endings(text: String) -> (String, bool) {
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
        assert!(editor.tabs[0].format.crlf);
        assert_eq!(editor.tabs[0].text, "<?php\necho 1;\n");
        editor.tabs[0].text = "<?php\necho 1;\r\necho 2;\n".into();
        editor.save(&ctx);
        assert_eq!(
            fs::read_to_string(root.join("windows.php"))?,
            "<?php\r\necho 1;\r\necho 2;\r\n"
        );
        assert!(!editor.tabs[0].dirty());

        editor.open_tab(Path::new("mixed.txt"));
        assert!(!editor.tabs[1].format.crlf);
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

    /// An app with one file, "zażółć" with `\r\n` in Windows-1250.
    fn windows_1250(root: &Path) -> io::Result<(Context, App)> {
        fs::write(root.join("a.txt"), b"za\xbf\xf3\xb3\xe6\r\n\x9c\r\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("a.txt"));
        assert_eq!(editor.tabs[0].text, "zażółć\nś\n", "{}", editor.status);
        Ok((ctx, editor))
    }

    #[test]
    fn saving_keeps_the_encoding_and_refuses_to_lose_a_character() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("a.txt");
        let (ctx, mut editor) = windows_1250(temp.path())?;
        assert_eq!(editor.tabs[0].format.encoding.to_string(), "Windows-1250");
        editor.tabs[0].text.push('ą');
        editor.save(&ctx);
        let saved = b"za\xbf\xf3\xb3\xe6\r\n\x9c\r\n\xb9";
        assert_eq!(fs::read(&file)?, saved);
        assert!(!editor.tabs[0].dirty());

        editor.tabs[0].text.push('🦀');
        editor.tabs[0].changes += 1;
        editor.save(&ctx);
        assert!(editor.status.contains("“🦀”"), "{}", editor.status);
        assert!(editor.tabs[0].dirty());
        editor.save_automatically(0, &ctx);
        crate::save::wait_for_writes(&mut editor, &ctx);
        assert!(editor.tabs[0].dirty());
        assert_eq!(fs::read(&file)?, saved);
        Ok(())
    }

    #[test]
    fn a_change_from_outside_is_read_in_the_encoding_of_the_tab() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("a.txt");
        // "ž" and "š": the second alone would read as "ą" in Windows-1250.
        fs::write(&file, b"\xe8e\xb9tina, \xbeena\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(temp.path(), &ctx);
        editor.open_tab(Path::new("a.txt"));
        assert_eq!(editor.tabs[0].text, "čeština, žena\n");
        fs::write(&file, b"my\xb9\n")?;
        editor.check_tab(0, &ctx);
        assert_eq!(editor.tabs[0].text, "myš\n");
        assert_eq!(editor.tabs[0].format.encoding.to_string(), "ISO-8859-2");

        // Its unsaved text goes on in the encoding of the tab.
        editor.tabs[0].text.push('š');
        editor.tabs[0].changes += 1;
        fs::write(&file, "ascii\n")?;
        editor.check_tab(0, &ctx);
        editor.keep_mine(0);
        editor.save(&ctx);
        assert_eq!(fs::read(&file)?, b"my\xb9\n\xb9");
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
