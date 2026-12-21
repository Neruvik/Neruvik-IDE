//! File operations behind the project tree: create, rename, copy and move entries,
//! and the text the tree puts on the clipboard. Nothing here touches the interface.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    Separator,
    Reserved,
    Dots,
    Trailing,
}

/// Names that are valid on every system Neruvik runs on, so a project shared between
/// them never holds a file that one of them cannot open.
///
/// # Errors
///
/// Says why the name cannot be used.
pub fn validate_name(name: &str) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if name.contains(['/', '\\']) {
        return Err(NameError::Separator);
    }
    if name
        .chars()
        .any(|c| c.is_control() || "<>:\"|?*".contains(c))
    {
        return Err(NameError::Reserved);
    }
    if name == "." || name == ".." {
        return Err(NameError::Dots);
    }
    if name.ends_with(['.', ' ']) {
        return Err(NameError::Trailing);
    }
    Ok(())
}

fn invalid(error: NameError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{error:?}"))
}

/// Create an empty file or a directory named `name` inside `parent`.
///
/// # Errors
///
/// Fails for an invalid name, a name already taken, or when writing fails.
pub fn create(parent: &Path, name: &str, directory: bool) -> io::Result<PathBuf> {
    validate_name(name).map_err(invalid)?;
    let path = parent.join(name);
    if directory {
        fs::create_dir(&path)?;
    } else {
        // `create_new` refuses a name that exists, so a file is never overwritten.
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
    }
    Ok(path)
}

/// Give `path` the name `name` in the same directory.
///
/// # Errors
///
/// Fails for an invalid name or when another entry already has it.
pub fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    validate_name(name).map_err(invalid)?;
    let target = path.with_file_name(name);
    if target == path {
        return Ok(target);
    }
    // A case-only change names the same entry on case-insensitive systems.
    let case_only =
        target.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
    if target.exists() && !case_only {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the name is taken",
        ));
    }
    fs::rename(path, &target)?;
    Ok(target)
}

/// A path in `directory` for an entry called `name`, with " copy" added until it is free.
pub fn free_name(directory: &Path, name: &str) -> PathBuf {
    let path = directory.join(name);
    if !path.exists() {
        return path;
    }
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    (1..u32::MAX)
        .map(|count| match count {
            1 => directory.join(format!("{stem} copy{extension}")),
            _ => directory.join(format!("{stem} copy {count}{extension}")),
        })
        .find(|candidate| !candidate.exists())
        .unwrap_or(path)
}

fn copy_recursive(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to).map(|_| ())
    }
}

fn entry_name(path: &Path) -> io::Result<&std::ffi::OsStr> {
    path.file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))
}

/// Copy `source` into `directory`, under a free name. A directory is copied whole.
///
/// # Errors
///
/// Fails when a directory would be copied into itself, or when copying fails.
pub fn copy_into(source: &Path, directory: &Path) -> io::Result<PathBuf> {
    if directory.starts_with(source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a directory cannot be copied into itself",
        ));
    }
    let target = free_name(directory, &entry_name(source)?.to_string_lossy());
    copy_recursive(source, &target)?;
    Ok(target)
}

/// Move `source` into `directory`, keeping its name.
///
/// # Errors
///
/// Fails when a directory would move into itself, when the name is taken there, or when
/// moving fails.
pub fn move_into(source: &Path, directory: &Path) -> io::Result<PathBuf> {
    if directory.starts_with(source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a directory cannot be moved into itself",
        ));
    }
    let target = directory.join(entry_name(source)?);
    if target == source {
        return Ok(target);
    }
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the name is taken",
        ));
    }
    relocate(source, &target)?;
    Ok(target)
}

/// Rename `source` to `target`, or copy and remove it when they are on different disks.
fn relocate(source: &Path, target: &Path) -> io::Result<()> {
    if fs::rename(source, target).is_err() {
        copy_recursive(source, target)?;
        if fs::symlink_metadata(source)?.is_dir() {
            fs::remove_dir_all(source)?;
        } else {
            fs::remove_file(source)?;
        }
    }
    Ok(())
}

/// Where `discard` puts what the person deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Disposal {
    /// The system trash: the Trash on macOS and Linux, the Recycle Bin on Windows.
    #[default]
    Trash,
    /// A folder that stands in for the trash, so a test or a QA run does not fill the
    /// person's own.
    Folder(PathBuf),
}

/// Take a file, or a directory with everything in it, out of the project: into the system
/// trash, so it can be put back. A link goes, not what it points to. When the trash cannot
/// take it, nothing is deleted.
///
/// # Errors
///
/// Fails for the project root itself (an empty or `.` path), for a path that does not exist,
/// or when the trash refuses the entry.
pub fn discard(path: &Path, disposal: &Disposal) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to delete a directory without a name",
        )
    })?;
    fs::symlink_metadata(path)?;
    match disposal {
        Disposal::Trash => trash::delete(path).map_err(io::Error::other),
        Disposal::Folder(folder) => {
            fs::create_dir_all(folder)?;
            relocate(path, &free_name(folder, &name.to_string_lossy()))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStyle {
    Absolute,
    Relative,
}

/// The path of `relative` as the tree copies it: from the project root on every system
/// for the relative form, so it reads the same in a commit message on any of them.
pub fn path_text(root: &Path, relative: &Path, style: PathStyle) -> String {
    match style {
        PathStyle::Absolute => root.join(relative).display().to_string(),
        PathStyle::Relative => relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary() -> tempfile::TempDir {
        tempfile::tempdir().expect("temporary directory")
    }

    #[test]
    fn names_that_break_on_some_system_are_refused() {
        assert_eq!(validate_name(""), Err(NameError::Empty));
        assert_eq!(validate_name("   "), Err(NameError::Empty));
        assert_eq!(validate_name("a/b"), Err(NameError::Separator));
        assert_eq!(validate_name("a\\b"), Err(NameError::Separator));
        assert_eq!(validate_name("a:b"), Err(NameError::Reserved));
        assert_eq!(validate_name("a?"), Err(NameError::Reserved));
        assert_eq!(validate_name(".."), Err(NameError::Dots));
        assert_eq!(validate_name("name."), Err(NameError::Trailing));
        assert_eq!(validate_name("lib.rs"), Ok(()));
        assert_eq!(validate_name(".gitignore"), Ok(()));
        assert_eq!(validate_name("zażółć gęślą.txt"), Ok(()));
    }

    #[test]
    fn create_makes_files_and_directories_and_never_overwrites() -> io::Result<()> {
        let dir = temporary();
        let file = create(dir.path(), "a.rs", false)?;
        fs::write(&file, "keep")?;
        assert!(create(dir.path(), "a.rs", false).is_err());
        assert_eq!(fs::read_to_string(&file)?, "keep");
        assert!(create(dir.path(), "sub", true)?.is_dir());
        assert!(create(dir.path(), "sub", true).is_err());
        assert!(create(dir.path(), "x/y", false).is_err());
        Ok(())
    }

    #[test]
    fn rename_refuses_a_taken_name_and_keeps_the_content() -> io::Result<()> {
        let dir = temporary();
        let a = create(dir.path(), "a.txt", false)?;
        fs::write(&a, "one")?;
        let b = create(dir.path(), "b.txt", false)?;
        assert!(rename(&a, "b.txt").is_err());
        assert!(a.exists() && b.exists());
        let c = rename(&a, "c.txt")?;
        assert_eq!(fs::read_to_string(c)?, "one");
        assert!(!a.exists());
        assert_eq!(rename(&b, "b.txt")?, b);
        Ok(())
    }

    #[test]
    fn copies_get_a_free_name() -> io::Result<()> {
        let dir = temporary();
        let file = create(dir.path(), "lib.rs", false)?;
        let first = copy_into(&file, dir.path())?;
        let second = copy_into(&file, dir.path())?;
        assert_eq!(first, dir.path().join("lib copy.rs"));
        assert_eq!(second, dir.path().join("lib copy 2.rs"));
        let plain = create(dir.path(), "LICENSE", false)?;
        assert_eq!(
            copy_into(&plain, dir.path())?,
            dir.path().join("LICENSE copy")
        );
        Ok(())
    }

    #[test]
    fn a_directory_is_copied_with_what_is_in_it_but_not_into_itself() -> io::Result<()> {
        let dir = temporary();
        let source = create(dir.path(), "src", true)?;
        fs::write(source.join("a.rs"), "a")?;
        fs::create_dir(source.join("ui"))?;
        fs::write(source.join("ui").join("b.rs"), "b")?;
        let copy = copy_into(&source, dir.path())?;
        assert_eq!(copy, dir.path().join("src copy"));
        assert_eq!(fs::read_to_string(copy.join("ui").join("b.rs"))?, "b");
        assert!(copy_into(&source, &source.join("ui")).is_err());
        assert!(move_into(&source, &source.join("ui")).is_err());
        Ok(())
    }

    #[test]
    fn move_keeps_the_name_and_refuses_to_overwrite() -> io::Result<()> {
        let dir = temporary();
        let file = create(dir.path(), "a.rs", false)?;
        fs::write(&file, "x")?;
        let target = create(dir.path(), "sub", true)?;
        let moved = move_into(&file, &target)?;
        assert_eq!(moved, target.join("a.rs"));
        assert!(!file.exists());
        let again = create(dir.path(), "a.rs", false)?;
        assert!(move_into(&again, &target).is_err());
        assert!(again.exists());
        assert_eq!(move_into(&moved, &target)?, moved);
        Ok(())
    }

    #[test]
    fn copied_paths_are_absolute_or_from_the_project_root() {
        let root = Path::new("/work/neruvik");
        let relative = Path::new("src").join("lib.rs");
        assert_eq!(
            path_text(root, &relative, PathStyle::Relative),
            "src/lib.rs"
        );
        assert_eq!(
            Path::new(&path_text(root, &relative, PathStyle::Absolute)),
            root.join("src").join("lib.rs")
        );
    }

    #[test]
    fn discard_moves_files_and_whole_directories_out_but_never_the_root() -> io::Result<()> {
        let dir = temporary();
        let bin = temporary();
        let disposal = Disposal::Folder(bin.path().join("trash"));
        let file = create(dir.path(), "a.txt", false)?;
        discard(&file, &disposal)?;
        assert!(!file.exists());
        assert!(bin.path().join("trash/a.txt").exists());
        let tree = create(dir.path(), "tree", true)?;
        fs::create_dir(tree.join("deep"))?;
        fs::write(tree.join("deep").join("x"), "x")?;
        discard(&tree, &disposal)?;
        assert!(!tree.exists());
        assert!(bin.path().join("trash/tree/deep/x").exists());
        assert!(discard(&dir.path().join("missing"), &disposal).is_err());
        assert!(discard(Path::new(""), &disposal).is_err());
        assert!(discard(Path::new(".."), &disposal).is_err());
        assert!(dir.path().exists());
        Ok(())
    }

    #[test]
    fn discarding_twice_keeps_both_in_the_trash() -> io::Result<()> {
        let dir = temporary();
        let bin = temporary();
        let disposal = Disposal::Folder(bin.path().to_path_buf());
        for text in ["one", "two"] {
            let file = dir.path().join("a.txt");
            fs::write(&file, text)?;
            discard(&file, &disposal)?;
        }
        assert_eq!(fs::read_to_string(bin.path().join("a.txt"))?, "one");
        assert_eq!(fs::read_to_string(bin.path().join("a copy.txt"))?, "two");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn discarding_a_link_leaves_what_it_points_to() -> io::Result<()> {
        let dir = temporary();
        let bin = temporary();
        let target = create(dir.path(), "real", true)?;
        fs::write(target.join("keep"), "x")?;
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link)?;
        discard(&link, &Disposal::Folder(bin.path().to_path_buf()))?;
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.join("keep").exists());
        Ok(())
    }
}
