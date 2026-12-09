//! One file opened on its own, outside any project: a quick look and an edit, with no
//! `.neruvik` and no project features.

use super::{
    pal, split_line_endings, ui::editor, with_line_endings, workspace, App, Closing, Context,
    FontId, Frame, Key, Path, PathBuf, RichText, Stroke, MAX_FILE,
};
use std::{fs, io};

/// A file Neruvik was started with, edited on its own.
pub struct File {
    path: PathBuf,
    text: String,
    saved: String,
    /// The file exactly as last read or written, to notice a change made elsewhere.
    disk: String,
    crlf: bool,
    highlight: Option<editor::Highlight>,
    changes: u64,
    auto_save: crate::autosave::State,
}

impl File {
    /// Read a text file of at most [`MAX_FILE`] bytes.
    ///
    /// # Errors
    ///
    /// Fails when the path is not a readable file, is too large, or is binary.
    pub fn open(path: &Path) -> io::Result<Self> {
        let path = dunce::canonicalize(path)?;
        let metadata = path.metadata()?;
        if !metadata.is_file() || metadata.len() > MAX_FILE {
            return Err(io::Error::other(t!("single.error.too_large")));
        }
        let disk = fs::read_to_string(&path)?;
        let (text, crlf) = split_line_endings(disk.clone());
        if text.contains('\0') {
            return Err(io::Error::other(t!("single.error.binary")));
        }
        Ok(Self {
            path,
            saved: text.clone(),
            disk,
            text,
            crlf,
            highlight: None,
            changes: 0,
            auto_save: crate::autosave::State::default(),
        })
    }

    pub fn dirty(&self) -> bool {
        self.text != self.saved
    }

    fn on_disk(&self, text: &str) -> String {
        with_line_endings(text, self.crlf)
    }

    /// Write the text back, refusing when the file changed on disk since it was read.
    ///
    /// # Errors
    ///
    /// Fails when the file changed on disk or cannot be written.
    pub fn save(&mut self) -> io::Result<()> {
        let disk = self.on_disk(&self.text);
        workspace::write_atomic_checked(&self.path, disk.as_bytes(), || {
            if dunce::canonicalize(&self.path)? != self.path
                || fs::read_to_string(&self.path)? != self.disk
            {
                return Err(io::Error::other(t!("single.error.changed_on_disk")));
            }
            Ok(())
        })?;
        self.saved.clone_from(&self.text);
        self.disk = disk;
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
    pub(super) fn single_view(&mut self, ctx: &Context) {
        Self::welcome_titlebar(ctx);
        let save_key = ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::S));
        let click = egui::TopBottomPanel::top("single-toolbar")
            .frame(
                Frame::new()
                    .fill(pal().side)
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .stroke(Stroke::new(1.0_f32, pal().line)),
            )
            .show(ctx, |ui| self.single_toolbar(ui))
            .inner;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal().base)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ctx, |ui| self.single_editor(ui));
        match click.or(save_key.then_some(Click::Save)) {
            Some(Click::Save) => self.save_single(),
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
            && ctx.memory(|memory| memory.has_focus(egui::Id::new("single-file")));
        let mode = self.preferences.auto_save;
        let dirty = mode != crate::preferences::AutoSave::Off && file.dirty();
        if file.auto_save.due(ctx, mode, file.changes, dirty, focused) {
            self.save_single();
            ctx.request_repaint();
        }
    }

    fn save_single(&mut self) {
        let Some(file) = &mut self.single else {
            return;
        };
        file.auto_save
            .attempted(self.preferences.auto_save, file.changes);
        self.status = match file.save() {
            Ok(()) => String::new(),
            Err(error) => t!("single.status.save_failed", error = error).into_owned(),
        };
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
                    .size(12.0)
                    .color(pal().muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!file.dirty(), egui::Button::new(t!("common.close")))
                    .on_disabled_hover_text(t!("single.close.tooltip"))
                    .clicked()
                {
                    click = Some(Click::Close);
                }
                if ui
                    .button(t!("single.reload"))
                    .on_hover_text(t!("single.reload.tooltip"))
                    .clicked()
                {
                    click = Some(Click::Reload);
                }
                if ui
                    .add_enabled(file.dirty(), egui::Button::new(t!("common.save")))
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
        let syntax = editor::syntax_for(&self.syntax, &file.path);
        let theme = &self.themes.themes["base16-ocean.dark"];
        let font = FontId::monospace(self.preferences.font_size);
        let row_height = self.preferences.row_height();
        let highlight = &mut file.highlight;
        let mut layout = |ui: &egui::Ui, text: &str, _: f32| {
            let source = editor::Source {
                syntax,
                syntax_set: &self.syntax,
                theme,
                font: &font,
                row_height,
            };
            highlight
                .get_or_insert_with(editor::Highlight::default)
                .galley(ui, text, &source)
        };
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            if egui::TextEdit::multiline(&mut file.text)
                .id(egui::Id::new("single-file"))
                .code_editor()
                .frame(false)
                .desired_width(f32::INFINITY)
                .font(font.clone())
                .layouter(&mut layout)
                .show(ui)
                .response
                .changed()
            {
                file.changes += 1;
            }
        });
    }

    /// Asked to close the window with unsaved changes in the file.
    fn single_closing(&mut self, ctx: &Context) {
        if self.closing != Closing::Asking {
            return;
        }
        egui::Window::new(t!("single.unsaved.title"))
            .id(egui::Id::new("unsaved_changes"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("single.unsaved.message"));
                ui.horizontal(|ui| {
                    if ui.button(t!("single.unsaved.back")).clicked() {
                        self.closing = Closing::No;
                    }
                    if ui.button(t!("single.unsaved.close")).clicked() {
                        self.closing = Closing::Allowed;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
