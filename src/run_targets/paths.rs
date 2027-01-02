//! Which file of the project a path of a target is. The texts are compared in the API of plugins,
//! and [`existing`] looks for a file without leaving the project on the way.

pub(crate) use neruvik_plugin_api::paths::{
    PathMap, is_absolute, join, relative, same_directory, settled,
};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// More symbolic links on the way to one file than anyone has.
const MOST_LINKS: usize = 32;

/// The file at a path of the project, with symbolic links followed. Each link is read before it
/// is followed, so that nothing outside the project is touched, not even to see if it is there.
pub(crate) fn existing(root: &Path, file: &str) -> Option<PathBuf> {
    let mut left: Vec<OsString> = Vec::new();
    for part in file.rsplit('/') {
        // On Windows a name of another system can hide a way out, such as `..\..`, or a stream.
        let mut names = Path::new(part).components();
        let one = matches!(
            (names.next(), names.next()),
            (Some(Component::Normal(name)), None) if name == part
        );
        if !one || cfg!(windows) && part.contains(':') {
            return None;
        }
        left.push(part.into());
    }
    let mut at = root.to_path_buf();
    let mut links = 0;
    let mut found = false;
    while let Some(part) = left.pop() {
        if part == ".." {
            if at == root {
                return None;
            }
            at.pop();
            continue;
        }
        let next = at.join(&part);
        let metadata = std::fs::symlink_metadata(&next).ok()?;
        if !metadata.file_type().is_symlink() {
            if !left.is_empty() && !metadata.is_dir() {
                return None;
            }
            found = metadata.is_file();
            at = next;
            continue;
        }
        links += 1;
        if links > MOST_LINKS {
            return None;
        }
        let link = std::fs::read_link(&next).ok()?;
        let mut way = dunce::simplified(&link);
        if way.is_absolute() {
            way = way.strip_prefix(root).ok()?;
            at = root.to_path_buf();
        }
        found = false;
        for part in way.components().rev() {
            match part {
                Component::Normal(name) => left.push(name.into()),
                Component::ParentDir => left.push("..".into()),
                Component::CurDir => {}
                Component::RootDir | Component::Prefix(_) => return None,
            }
        }
    }
    found.then_some(at)
}

#[cfg(all(test, unix))]
mod tests;
