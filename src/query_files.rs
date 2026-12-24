//! Native file selection shared by request panels and file-backed service editors.
use crate::App;
use egui::{Context, Id};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

pub(super) fn extension(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?;
    ["es", "sql", "http"]
        .into_iter()
        .find(|candidate| ext.eq_ignore_ascii_case(candidate))
}

fn dialog(ctx: &Context, root: &Path, ext: &str) -> rfd::FileDialog {
    let last =
        ctx.data(|data| data.get_temp::<PathBuf>(Id::unique(("query-directory", root, ext))));
    rfd::FileDialog::new()
        .set_directory(last.as_deref().filter(|dir| dir.is_dir()).unwrap_or(root))
        .add_filter(ext.to_ascii_uppercase(), &[ext])
}

pub(super) fn pick(ctx: &Context, root: &Path, ext: &str, save: bool) -> Option<PathBuf> {
    let dialog = dialog(ctx, root, ext);
    let mut path = if save {
        dialog.set_file_name(format!("query.{ext}")).save_file()?
    } else {
        dialog.pick_file()?
    };
    if save && path.extension().is_none() {
        path.set_extension(ext);
    }
    if let Some(parent) = path.parent() {
        ctx.data_mut(|data| {
            data.insert_temp(
                Id::unique(("query-directory", root, ext)),
                parent.to_owned(),
            )
        });
    }
    Some(path)
}

// Publish only complete files. A save-as must never replace another tab's backing file.
pub(super) fn create(path: &Path, ext: &str, bytes: &[u8]) -> io::Result<()> {
    if extension(path) != Some(ext) {
        return Err(io::Error::other(
            t!("query_file.extension", ext = ext).into_owned(),
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other(t!("workspace.no_parent").into_owned()))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist_noclobber(path).map_err(|failure| {
        if failure.error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                t!("query_file.exists").into_owned(),
            )
        } else {
            failure.error
        }
    })?;
    Ok(())
}

impl App {
    pub(super) fn query_file_dialog(&mut self, ctx: &Context, index: usize, save: bool) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let Some(ext) = extension(&tab.relative) else {
            return;
        };
        let Some(path) = pick(ctx, workspace.root(), ext, save) else {
            return;
        };
        self.apply_query_file(index, &path, ext, save);
    }

    fn apply_query_file(&mut self, index: usize, path: &Path, ext: &str, save: bool) {
        let tab = &self.tabs[index];
        if save
            && let Err(error) = tab
                .format
                .encode(&tab.text)
                .map_err(io::Error::other)
                .and_then(|bytes| create(path, ext, &bytes))
        {
            self.status = format!("{} · {error}", path.display());
            return;
        }
        self.open_tab(path);
        if self.open_problem.is_none() && self.status.is_empty() {
            self.status = path.display().to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn copies_reopen_outside_the_project_without_changing_the_original() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir(&root)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        for (ext, text) in [
            ("sql", "SELECT 1;"),
            ("http", "GET https://example.com"),
            ("es", "GET /_search"),
        ] {
            let source = root.join(format!("original.{ext}"));
            fs::write(&source, "old\r\n")?;
            app.open_tab(&source);
            let index = app.active.expect("source");
            app.tabs[index].text = format!("{text}\n");
            let copy = temp.path().join(format!("saved query.{ext}"));
            app.apply_query_file(index, &copy, ext, true);
            assert_eq!(fs::read_to_string(&source)?, "old\r\n");
            assert_eq!(fs::read_to_string(&copy)?, format!("{text}\r\n"));
            assert!(app.tabs[index].dirty());
            let opened = &app.tabs[app.active.expect("copy")];
            assert!(opened.external());
            assert_eq!(opened.text, app.tabs[index].text);
            assert_eq!(app.status, copy.display().to_string());
        }
        Ok(())
    }

    #[test]
    fn a_copy_cannot_replace_a_file_or_change_its_type() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("query.sql");
        assert!(create(&file, "es", b"GET /").is_err());
        assert!(!file.exists());
        create(&file, "sql", b"SELECT 1;")?;
        assert_eq!(
            create(&file, "sql", b"SELECT 2;").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&file)?, b"SELECT 1;");
        Ok(())
    }
}
