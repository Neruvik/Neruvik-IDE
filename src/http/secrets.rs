//! The names of the secrets of a project, kept next to its data. The values live in the
//! system's credential store; this file never holds one.
//!
//! Nothing here touches the editor, so the module can move into a plugin.

use std::{collections::BTreeMap, fs, io, path::Path};

const FILE: &str = "secrets.json";

/// The names of the secrets of each environment ("" is no environment).
type Index = BTreeMap<String, Vec<String>>;

fn read(folder: &Path) -> Index {
    fs::read_to_string(folder.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The secrets that exist for `environment`.
pub fn names(folder: &Path, environment: Option<&str>) -> Vec<String> {
    read(folder)
        .remove(environment.unwrap_or_default())
        .unwrap_or_default()
}

fn write(folder: &Path, index: &Index) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    fs::write(folder.join(FILE), serde_json::to_string_pretty(index)?)
}

/// Records that `name` is a secret of `environment`.
///
/// # Errors
///
/// Fails when the index cannot be written.
pub fn add(folder: &Path, environment: Option<&str>, name: &str) -> io::Result<()> {
    let mut index = read(folder);
    let names = index
        .entry(environment.unwrap_or_default().to_owned())
        .or_default();
    if !names.iter().any(|known| known == name) {
        names.push(name.to_owned());
        names.sort();
    }
    write(folder, &index)
}

/// Forgets that `name` is a secret of `environment`.
///
/// # Errors
///
/// Fails when the index cannot be written.
pub fn remove(folder: &Path, environment: Option<&str>, name: &str) -> io::Result<()> {
    let mut index = read(folder);
    if let Some(names) = index.get_mut(environment.unwrap_or_default()) {
        names.retain(|known| known != name);
    }
    index.retain(|_, names| !names.is_empty());
    write(folder, &index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_kept_per_environment_and_never_twice() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        add(dir.path(), Some("dev"), "token")?;
        add(dir.path(), Some("dev"), "token")?;
        add(dir.path(), None, "key")?;
        assert_eq!(names(dir.path(), Some("dev")), ["token"]);
        assert_eq!(names(dir.path(), None), ["key"]);
        assert_eq!(names(dir.path(), Some("prod")), Vec::<String>::new());
        remove(dir.path(), Some("dev"), "token")?;
        assert_eq!(names(dir.path(), Some("dev")), Vec::<String>::new());
        Ok(())
    }
}
