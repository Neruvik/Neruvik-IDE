//! Files dragged onto the window from outside Neruvik.
//!
//! A file dropped on the editor opens as a tab for a quick look and an edit, without
//! becoming part of the project. Only a file dropped on the project tree is copied
//! into the project, into the folder under the pointer.

use super::{App, Context, FontId, Path, PathBuf, pal};
use std::{fs, io};

/// Where files can land during this frame, filled in while drawing.
#[derive(Default)]
pub struct Drops {
    /// The project tree's visible area and each row with the folder it stands for.
    pub tree: Option<(egui::Rect, Vec<(egui::Rect, PathBuf)>)>,
}

impl Drops {
    /// The project folder (relative, empty for the root) and the row under `pointer`,
    /// when the pointer is over the project tree.
    fn folder_at(&self, pointer: egui::Pos2) -> Option<(PathBuf, Option<egui::Rect>)> {
        let (area, rows) = self.tree.as_ref()?;
        if !area.contains(pointer) {
            return None;
        }
        Some(
            rows.iter()
                .find(|(rect, _)| rect.contains(pointer))
                .map_or((PathBuf::new(), None), |(rect, folder)| {
                    (folder.clone(), Some(*rect))
                }),
        )
    }
}

/// Copy a file into `folder` without replacing a file of the same name.
///
/// # Errors
///
/// Fails when the source is not a file, when the folder already holds a file of that
/// name, or when copying fails.
pub fn copy_into(source: &Path, folder: &Path) -> io::Result<PathBuf> {
    if !source.is_file() {
        return Err(io::Error::other(t!("drop.error.only_files")));
    }
    let file_name = source
        .file_name()
        .ok_or_else(|| io::Error::other(t!("drop.error.no_name")))?;
    let target = folder.join(file_name);
    // create_new refuses an existing file, so nothing in the project is overwritten.
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => {
                io::Error::other(t!("drop.error.exists", name = file_name.to_string_lossy()))
            }
            _ => error,
        })?;
    let copied = fs::File::open(source).and_then(|mut input| io::copy(&mut input, &mut output));
    if let Err(error) = copied {
        // A half-written copy would look like a real project file.
        drop(output);
        let _ = fs::remove_file(&target);
        return Err(error);
    }
    Ok(target)
}

/// The pointer in window points, read from the system: during a drag from another
/// program the window gets no pointer events.
#[cfg(windows)]
fn pointer(ctx: &Context) -> Option<egui::Pos2> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes the cursor's screen position into the POINT,
    // which lives for the whole call.
    if unsafe { GetCursorPos(&raw mut point) } == 0 {
        return None;
    }
    let inner = ctx.input(|input| input.viewport().inner_rect)?;
    let scale = ctx.pixels_per_point();
    Some(egui::pos2(point.x as f32 / scale, point.y as f32 / scale) - inner.min.to_vec2())
}

/// Other systems do not report the pointer during a drag, so every drop opens a tab.
#[cfg(not(windows))]
fn pointer(_: &Context) -> Option<egui::Pos2> {
    None
}

impl App {
    /// Show where dragged files would land and handle the ones dropped this frame.
    /// Call before drawing: the project tree's rows are the ones from the last frame.
    pub(super) fn handle_drops(&mut self, ctx: &Context) {
        let (hovering, dropped) = ctx.input(|input| {
            (
                !input.raw.hovered_files.is_empty(),
                input
                    .raw
                    .dropped_files
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .collect::<Vec<_>>(),
            )
        });
        let folder = pointer(ctx)
            .filter(|_| self.workspace.is_some())
            .and_then(|at| self.drops.folder_at(at));
        if hovering {
            // The window gets no events while something is dragged over it.
            ctx.request_repaint();
            self.paint_drop_hint(ctx, folder.as_ref());
        }
        for path in dropped {
            match &folder {
                Some((folder, _)) => self.drop_into_project(&path, folder, ctx),
                None => self.drop_to_open(&path, ctx),
            }
        }
        self.drops.tree = None;
    }

    /// A frame around the folder the file would be copied into, or a note that it opens
    /// outside the project.
    fn paint_drop_hint(&self, ctx: &Context, folder: Option<&(PathBuf, Option<egui::Rect>)>) {
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("drop-hint"),
        ));
        let screen = ctx.content_rect();
        let (frame, text) = match folder {
            Some((folder, row)) => {
                let shown = if folder.as_os_str().is_empty() {
                    t!("drop.hint.project_root").into_owned()
                } else {
                    folder.display().to_string()
                };
                let area = self.drops.tree.as_ref().map_or(screen, |(area, _)| *area);
                (
                    row.unwrap_or(area),
                    t!("drop.hint.copy_to", folder = shown).into_owned(),
                )
            }
            None if self.workspace.is_some() => {
                (screen.shrink(4.0), t!("drop.hint.preview").into_owned())
            }
            None => (screen.shrink(4.0), t!("drop.hint.open").into_owned()),
        };
        painter.rect_filled(frame, 6.0, pal().accent.gamma_multiply(0.12));
        painter.rect_stroke(
            frame,
            6.0,
            egui::Stroke::new(2.0_f32, pal().accent),
            egui::StrokeKind::Inside,
        );
        let label = painter.layout_no_wrap(text, FontId::proportional(15.0), pal().ink);
        let at = egui::pos2(
            screen.center().x - label.size().x / 2.0,
            screen.bottom() - 64.0,
        );
        let back = egui::Rect::from_min_size(at, label.size()).expand(10.0);
        painter.rect_filled(back, 8.0, pal().card);
        painter.galley(at, label, pal().ink);
    }

    /// A file dropped on the project tree: copied into that folder and opened.
    fn drop_into_project(&mut self, source: &Path, folder: &Path, ctx: &Context) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        match copy_into(source, &workspace.root().join(folder)) {
            Ok(target) => {
                workspace.refresh(ctx);
                let relative = folder.join(target.file_name().unwrap_or_default());
                // An older message must not hide this copy; an error opening it may.
                self.status.clear();
                if is_text(&target) {
                    self.open_to_read(&relative);
                }
                if self.status.is_empty() {
                    self.status = t!("drop.status.copied", path = relative.display()).into_owned();
                }
            }
            Err(error) => {
                self.status = t!(
                    "drop.status.copy_failed",
                    name = crate::name(source),
                    error = error
                )
                .into_owned();
            }
        }
    }

    /// A file dropped anywhere else: a tab outside the project, or, with no project
    /// open, the single-file view; a folder dropped there opens as a project.
    fn drop_to_open(&mut self, path: &Path, ctx: &Context) {
        if self.workspace.is_some() {
            if crate::images::media_type(path).is_some() {
                // A picture is for the agent: the editor cannot show it anyway.
                self.attach_image_file(path);
            } else if path.is_dir() {
                self.status = t!("drop.status.folder_hint").into_owned();
            } else {
                // An absolute path keeps a file outside the project out of it.
                self.open_to_read(&dunce::canonicalize(path).unwrap_or_else(|_| path.into()));
            }
        } else if self
            .single
            .as_ref()
            .is_some_and(crate::single::File::saving)
        {
            self.status = t!("app.status.saving").into_owned();
        } else if path.is_dir() {
            if self.single.as_ref().is_some_and(crate::single::File::dirty) {
                self.status = t!("drop.status.save_before_project").into_owned();
            } else {
                self.single = None;
                self.open_project(path, ctx);
            }
        } else if self.single.as_ref().is_some_and(crate::single::File::dirty) {
            self.status = t!("drop.status.save_before_next").into_owned();
        } else {
            self.open_single(path);
        }
    }
}

/// Whether the editor can open the file: text, not binary, within its size limit.
fn is_text(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.len() <= super::MAX_FILE)
        && fs::read(path)
            .is_ok_and(|bytes| !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_into_the_project_never_overwrites() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let outside = temp.path().join("outside");
        let project = temp.path().join("project/src");
        fs::create_dir_all(&outside)?;
        fs::create_dir_all(&project)?;
        fs::write(outside.join("notes.md"), "new")?;
        fs::write(project.join("taken.md"), "old")?;
        fs::write(outside.join("taken.md"), "new")?;

        let copied = copy_into(&outside.join("notes.md"), &project)?;
        assert_eq!(copied, project.join("notes.md"));
        assert_eq!(fs::read_to_string(&copied)?, "new");

        assert!(copy_into(&outside.join("taken.md"), &project).is_err());
        assert_eq!(fs::read_to_string(project.join("taken.md"))?, "old");
        assert!(copy_into(&outside, &project).is_err());
        assert!(is_text(&copied));
        fs::write(outside.join("image.bin"), [0_u8, 1, 2])?;
        assert!(!is_text(&outside.join("image.bin")));
        Ok(())
    }

    #[test]
    fn a_dropped_binary_file_reports_its_copy_over_an_older_message() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let outside = temp.path().join("outside");
        let root = temp.path().join("project");
        fs::create_dir_all(&outside)?;
        fs::create_dir_all(&root)?;
        fs::write(outside.join("image.bin"), [0_u8, 1, 2])?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.status = "missing.txt · No such file".into();

        editor.drop_into_project(&outside.join("image.bin"), Path::new(""), &ctx);
        assert_eq!(editor.status, "Copied into the project: image.bin");
        assert!(editor.tabs.is_empty());
        Ok(())
    }

    #[test]
    fn the_folder_under_the_pointer_receives_the_drop() {
        let row = egui::Rect::from_min_size(egui::pos2(0.0, 20.0), egui::vec2(200.0, 20.0));
        let drops = Drops {
            tree: Some((
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 400.0)),
                vec![(row, PathBuf::from("src"))],
            )),
        };
        assert_eq!(
            drops.folder_at(egui::pos2(10.0, 30.0)),
            Some((PathBuf::from("src"), Some(row)))
        );
        assert_eq!(
            drops.folder_at(egui::pos2(10.0, 300.0)),
            Some((PathBuf::new(), None))
        );
        assert_eq!(drops.folder_at(egui::pos2(300.0, 30.0)), None);
    }
}
