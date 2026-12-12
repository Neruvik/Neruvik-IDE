//! Keeps the files with private values out of Git.
//!
//! Nothing here touches the editor, so the module can move into a plugin.

use super::env::PRIVATE_FILE;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

/// The patterns that cover every file with private values.
pub const PATTERNS: [&str; 3] = [PRIVATE_FILE, ".env.local", ".env.*.local"];

/// The `files` (relative to `root`) that `root`'s Git repository does not ignore. A project
/// that is not a repository, or a machine without Git, has none to report.
pub fn unignored(root: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    if files.is_empty() || !root.join(".git").exists() {
        return Vec::new();
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--"])
        .args(files)
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    // Status 1 means that none is ignored; anything above, that this is not a usable repository.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Vec::new();
    }
    let ignored = String::from_utf8_lossy(&output.stdout);
    files
        .iter()
        .filter(|file| {
            !ignored
                .lines()
                .any(|line| Path::new(line) == file.as_path())
        })
        .cloned()
        .collect()
}

/// The patterns that `.gitignore` of `root` does not list yet.
pub fn missing(root: &Path) -> Vec<&'static str> {
    let text = fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
    PATTERNS
        .into_iter()
        .filter(|pattern| !text.lines().any(|line| line.trim() == *pattern))
        .collect()
}

/// Adds the missing patterns to the `.gitignore` of `root`, and returns them.
///
/// # Errors
///
/// Fails when the file cannot be written.
pub fn add(root: &Path) -> io::Result<Vec<&'static str>> {
    let missing = missing(root);
    if missing.is_empty() {
        return Ok(missing);
    }
    let path = root.join(".gitignore");
    let mut text = fs::read_to_string(&path).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("\n# Neruvik HTTP client: private values\n");
    for pattern in &missing {
        text.push_str(pattern);
        text.push('\n');
    }
    fs::write(path, text)?;
    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_patterns_are_appended_once_and_nothing_else_changes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join(".gitignore"), "target\n.env.local")?;
        assert_eq!(missing(dir.path()), [PRIVATE_FILE, ".env.*.local"]);
        assert_eq!(add(dir.path())?, [PRIVATE_FILE, ".env.*.local"]);
        let text = fs::read_to_string(dir.path().join(".gitignore"))?;
        assert!(
            text.starts_with("target\n.env.local\n\n# Neruvik"),
            "{text}"
        );
        assert!(text.ends_with(".env.*.local\n"), "{text}");
        assert_eq!(add(dir.path())?, Vec::<&str>::new());
        assert_eq!(fs::read_to_string(dir.path().join(".gitignore"))?, text);
        Ok(())
    }

    #[test]
    fn git_is_asked_which_files_it_ignores() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let files = [
            PathBuf::from(PRIVATE_FILE),
            PathBuf::from("api/.env.dev.local"),
        ];
        assert_eq!(
            unignored(dir.path(), &files),
            Vec::<PathBuf>::new(),
            "no repository"
        );
        if !Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .arg("init")
            .arg("-q")
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(());
        }
        assert_eq!(unignored(dir.path(), &files), files);
        add(dir.path())?;
        assert_eq!(unignored(dir.path(), &files), Vec::<PathBuf>::new());
        assert_eq!(
            unignored(dir.path(), &[PathBuf::from("api/.env")]),
            [PathBuf::from("api/.env")]
        );
        Ok(())
    }
}
