//! One file opened on its own, outside any project: a quick look and an edit, with no
//! `.neruvik` and no project features.

use super::{
    App, Closing, Context, FileText, FontId, Format, Frame, Key, Path, PathBuf, RichText, Stroke,
    Ui,
    large_file::{self, LargeFile, Opened},
    pal,
    preferences::AutoSave,
    save::{SaveSnapshot, SaveTrigger},
    ui::editor,
};
use crate::button::ActionButton;
use crate::dialog::{Answer, Confirm};
use crate::theme::text;
use std::{
    io,
    sync::mpsc::{Receiver, TryRecvError},
};

/// A file Neruvik was started with, edited on its own.
pub struct File {
    path: PathBuf,
    text: String,
    saved: String,
    /// The file exactly as last read or written, to notice a change made elsewhere.
    disk: Vec<u8>,
    format: Format,
    highlight: Option<editor::Highlight>,
    changes: u64,
    auto_save: crate::autosave::State,
    pending_write: Option<PendingWrite>,
    /// The file is too large to edit: `text` is empty, and this has what is shown.
    large: Option<LargeFile>,
}

struct PendingWrite {
    revision: u64,
    result: Receiver<io::Result<SaveSnapshot>>,
    follow_up: Option<(SaveTrigger, u64)>,
}

impl File {
    /// Read a text file, or have it shown for reading only when it is large.
    ///
    /// # Errors
    ///
    /// Fails when the path is not a readable file, is too large even for reading, or is not text.
    pub fn open(path: &Path) -> io::Result<Self> {
        let path = dunce::canonicalize(path)?;
        let metadata = path.metadata()?;
        let (FileText { text, disk, format }, large) = match large_file::open(&path, &metadata)? {
            Opened::Text(file) => (file, None),
            Opened::Large => (FileText::default(), Some(LargeFile::new())),
        };
        Ok(Self {
            path,
            saved: text.clone(),
            disk,
            text,
            format,
            highlight: None,
            changes: 0,
            auto_save: crate::autosave::State::default(),
            pending_write: None,
            large,
        })
    }

    pub fn dirty(&self) -> bool {
        self.large.is_none() && self.text != self.saved
    }

    pub(super) fn saving(&self) -> bool {
        self.pending_write.is_some()
    }

    fn snapshot(&self) -> io::Result<SaveSnapshot> {
        let disk = self.format.encode(&self.text).map_err(io::Error::other)?;
        Ok(SaveSnapshot {
            file: FileText {
                text: self.text.clone(),
                disk,
                format: self.format,
            },
            previous_disk: self.disk.clone(),
            formatted: false,
            warning: None,
            conflict: t!("single.error.changed_on_disk").into_owned(),
        })
    }

    /// Write the text back, refusing when the file changed on disk since it was read.
    ///
    /// # Errors
    ///
    /// Fails when the file changed on disk or cannot be written, or when its encoding lacks a
    /// character of the text.
    pub fn save(&mut self) -> io::Result<()> {
        let written = self.snapshot()?.write(&self.path)?;
        self.saved = written.file.text;
        self.disk = written.file.disk;
        Ok(())
    }
}

/// What was clicked in the file's toolbar.
enum Click {
    Save,
    Reload,
    Close,
}

impl App {
    /// Open a file on its own, without treating its folder as a project.
    pub(super) fn open_single(&mut self, path: &Path) {
        if self.single.as_ref().is_some_and(File::saving) {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        match File::open(path) {
            Ok(file) => {
                self.single = Some(file);
                self.status.clear();
            }
            Err(error) => {
                self.status = t!(
                    "single.status.open_failed",
                    path = crate::welcome::display_path(path),
                    error = error
                )
                .into_owned();
            }
        }
    }

    /// The window while a single file is open: title bar, toolbar, editor.
    pub(super) fn single_view(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        Self::welcome_titlebar(root);
        let save_key = ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::S));
        let click = egui::Panel::top("single-toolbar")
            .frame(
                Frame::new()
                    .fill(pal().side)
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .stroke(Stroke::new(1.0_f32, pal().line)),
            )
            .show(root, |ui| self.single_toolbar(ui))
            .inner;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal().base)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(root, |ui| self.single_editor(ui));
        match click.or(save_key.then_some(Click::Save)) {
            Some(Click::Save) => self.save_single(ctx, SaveTrigger::Manual),
            Some(Click::Reload) => {
                if let Some(path) = self.single.as_ref().map(|file| file.path.clone()) {
                    self.open_single(&path);
                }
            }
            Some(Click::Close) => {
                self.single = None;
                self.status.clear();
            }
            None => self.auto_save_single(ctx),
        }
        self.single_closing(ctx);
    }

    fn auto_save_single(&mut self, ctx: &Context) {
        let Some(file) = self.single.as_mut().filter(|_| self.closing == Closing::No) else {
            return;
        };
        let focused = ctx.input(|input| input.focused)
            && ctx.memory(|memory| memory.has_focus(egui::Id::unique("single-file")));
        let mode = self.preferences.auto_save;
        let edited_during_write = file
            .pending_write
            .as_ref()
            .is_some_and(|write| write.revision != file.changes);
        let dirty = mode != AutoSave::Off && (file.dirty() || edited_during_write);
        if file.auto_save.due(ctx, mode, file.changes, dirty, focused) {
            self.save_single(ctx, SaveTrigger::Automatic);
        }
    }

    fn save_single(&mut self, ctx: &Context, trigger: SaveTrigger) {
        let Some(file) = &mut self.single else {
            return;
        };
        if file.large.is_some() {
            self.status = t!("large_file.status.read_only").into_owned();
            return;
        }
        file.auto_save
            .attempted(self.preferences.auto_save, file.changes);
        if let Some(write) = &mut file.pending_write {
            if trigger == SaveTrigger::Manual
                || !matches!(write.follow_up, Some((SaveTrigger::Manual, _)))
            {
                write.follow_up = Some((trigger, file.changes));
            }
            return;
        }

        let result = if trigger == SaveTrigger::Manual {
            file.save()
        } else {
            file.snapshot()
                .and_then(|snapshot| self.save_writer.queue(file.path.clone(), snapshot, ctx))
                .map(|result| {
                    file.pending_write = Some(PendingWrite {
                        revision: file.changes,
                        result,
                        follow_up: None,
                    });
                })
        };
        self.status = match result {
            Ok(()) => String::new(),
            Err(error) => t!("single.status.save_failed", error = error).into_owned(),
        };
    }

    pub(super) fn poll_single_save(&mut self, ctx: &Context) {
        let Some(file) = &mut self.single else {
            return;
        };
        let Some(write) = &file.pending_write else {
            return;
        };
        let result = match write.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(error @ TryRecvError::Disconnected) => Err(io::Error::other(error)),
        };
        let follow_up = write.follow_up;
        file.pending_write = None;
        self.status = match result {
            Ok(written) => {
                file.saved = written.file.text;
                file.disk = written.file.disk;
                String::new()
            }
            Err(error) => t!("single.status.save_failed", error = error).into_owned(),
        };
        match follow_up {
            Some((SaveTrigger::Manual, _)) => self.save_single(ctx, SaveTrigger::Manual),
            Some((SaveTrigger::Automatic, revision))
                if revision == file.changes
                    && self.closing == Closing::No
                    && self.preferences.auto_save != AutoSave::Off
                    && file.dirty() =>
            {
                self.save_single(ctx, SaveTrigger::Automatic);
            }
            _ => {}
        }
    }

    /// The path, whether it has changes, the last error, and the buttons.
    fn single_toolbar(&self, ui: &mut egui::Ui) -> Option<Click> {
        let file = self.single.as_ref()?;
        let mut click = None;
        ui.horizontal(|ui| {
            let mark = if file.dirty() { "● " } else { "" };
            ui.label(RichText::new(format!("{mark}{}", crate::name(&file.path))).strong());
            ui.label(
                RichText::new(crate::welcome::display_path(&file.path))
                    .size(text::SMALL)
                    .color(pal().muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !file.dirty() && !file.saving(),
                        ActionButton::secondary(t!("common.close")).toolbar(),
                    )
                    .on_disabled_hover_text(t!("single.close.tooltip"))
                    .clicked()
                {
                    click = Some(Click::Close);
                }
                if ui
                    .add_enabled(
                        !file.saving(),
                        ActionButton::secondary(t!("single.reload")).toolbar(),
                    )
                    .on_hover_text(t!("single.reload.tooltip"))
                    .clicked()
                {
                    click = Some(Click::Reload);
                }
                if ui
                    .add_enabled(
                        file.dirty(),
                        ActionButton::secondary(t!("common.save")).toolbar(),
                    )
                    .on_hover_text("Ctrl+S")
                    .clicked()
                {
                    click = Some(Click::Save);
                }
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).color(pal().error));
                }
            });
        });
        click
    }

    /// The file's text with syntax colors.
    fn single_editor(&mut self, ui: &mut egui::Ui) {
        let Some(file) = &mut self.single else {
            return;
        };
        if let Some(large) = &mut file.large {
            let look = large_file::Look {
                font: FontId::monospace(self.preferences.font_size),
                row_height: self.preferences.row_height(),
                line_numbers: self.preferences.line_numbers,
                take_focus: false,
                front: true,
            };
            if large.ui(ui, egui::Id::unique("single-large-file"), &file.path, &look) {
                self.status = t!("large_file.status.read_only").into_owned();
            }
            return;
        }
        let syntax_set = editor::file_syntax_set(&self.syntax, &file.path);
        let syntax = editor::syntax_for(syntax_set, &file.path);
        let theme = &self.themes.themes["base16-ocean.dark"];
        let font = FontId::monospace(self.preferences.font_size);
        let row_height = self.preferences.row_height();
        let highlight = &mut file.highlight;
        let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
            let source = editor::Source {
                syntax,
                syntax_set,
                theme,
                font: &font,
                row_height,
                gaps: &[],
                wrap: f32::INFINITY,
            };
            highlight
                .get_or_insert_with(editor::Highlight::default)
                .galley(ui, text.as_str(), &source)
        };
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            #[expect(clippy::disallowed_methods, reason = "the editor of a single file")]
            let edit = egui::TextEdit::multiline(&mut file.text)
                .id(egui::Id::unique("single-file"))
                .code_editor()
                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
                .desired_width(f32::INFINITY)
                .font(font.clone())
                .layouter(&mut layout);
            if edit.show(ui).response.changed() {
                file.changes += 1;
            }
        });
    }

    /// Asked to close the window with unsaved changes in the file.
    fn single_closing(&mut self, ctx: &Context) {
        if self.closing != Closing::Asking {
            return;
        }
        let unsaved = self.single.as_ref().is_some_and(File::dirty);
        let title = if unsaved {
            t!("single.unsaved.title")
        } else {
            t!("shell.closing.confirm_title")
        };
        let close = if unsaved {
            t!("single.unsaved.close")
        } else {
            t!("shell.closing.quit")
        };
        let mut question =
            Confirm::new("unsaved_changes", title, close).cancel(t!("single.unsaved.back"));
        if unsaved {
            question = question.danger();
        }
        let answer = question.show(ctx, |ui| {
            ui.label(if unsaved {
                t!("single.unsaved.message")
            } else {
                t!("shell.closing.confirm")
            });
        });
        match answer {
            Some(Answer::Confirm) => self.end_and_close(ctx),
            Some(_) => self.closing = Closing::No,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn background_save_keeps_newer_standalone_edits_dirty() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("notes.txt");
        fs::write(&path, "original")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.open_single(&path);
        let file = app.single.as_mut().expect("standalone file");
        file.text = "autosaved".into();
        file.changes += 1;
        app.save_single(&ctx, SaveTrigger::Automatic);

        let file = app.single.as_mut().expect("standalone file");
        let write = file.pending_write.as_mut().expect("autosave queued");
        let written = write
            .result
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(io::Error::other)??;
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok(written)).expect("result receiver is open");
        write.result = receiver;
        file.text = "newer edit".into();
        file.changes += 1;
        app.poll_single_save(&ctx);

        let file = app.single.as_ref().expect("standalone file");
        assert_eq!(fs::read_to_string(&path)?, "autosaved");
        assert_eq!(file.text, "newer edit");
        assert!(file.dirty());
        app.save_single(&ctx, SaveTrigger::Manual);
        assert_eq!(fs::read_to_string(path)?, "newer edit");
        Ok(())
    }

    #[test]
    fn a_single_file_keeps_line_endings_and_creates_no_neruvik_folder() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("CLAUDE.md");
        fs::write(&path, "# a\r\nb\r\n")?;
        let mut file = File::open(&path)?;
        assert_eq!(file.text, "# a\nb\n");
        file.text.push_str("c\n");
        assert!(file.dirty());
        file.save()?;
        assert_eq!(fs::read_to_string(&path)?, "# a\r\nb\r\nc\r\n");
        assert!(!file.dirty());
        assert!(!temp.path().join(".neruvik").exists());

        fs::write(&path, "changed elsewhere\n")?;
        file.text.push_str("d\n");
        assert!(file.save().is_err());
        assert!(File::open(temp.path()).is_err());
        Ok(())
    }

    #[test]
    fn a_file_with_doubled_carriage_returns_can_still_be_saved() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("notes.txt");
        // As the old pasted-CRLF bug left files.
        fs::write(&path, "a\r\r\n")?;
        let mut file = File::open(&path)?;
        file.text.push_str("b\n");
        file.save()?;
        assert_eq!(fs::read_to_string(&path)?, "a\r\nb\r\n");
        assert!(!file.dirty());

        fs::write(&path, "changed elsewhere\r\n")?;
        file.text.push_str("c\n");
        assert!(file.save().is_err());
        assert_eq!(fs::read_to_string(&path)?, "changed elsewhere\r\n");
        Ok(())
    }

    #[test]
    fn pasted_crlf_text_is_saved_without_doubled_carriage_returns() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("notes.txt");
        fs::write(&path, "a\r\n")?;
        let mut file = File::open(&path)?;
        file.text.push_str("pasted\r\nlines\r\n");
        file.save()?;
        assert_eq!(fs::read_to_string(&path)?, "a\r\npasted\r\nlines\r\n");
        assert!(!file.dirty());
        Ok(())
    }
}
