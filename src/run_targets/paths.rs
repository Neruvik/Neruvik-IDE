//! Which file of the project a path of a target is, and the other way round.
//!
//! [`PathMap`] only compares texts: it never touches the disk and knows nothing of kinds of
//! targets. [`existing`] looks for a file without leaving the project on the way.

use neruvik_plugin_api::targets::PathPair;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// More symbolic links on the way to one file than anyone has.
const MOST_LINKS: usize = 32;

/// An absolute path without what does not change it, such as `.`, `..` and doubled separators.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    /// Empty, a drive such as `c:`, or `\\host\share`, both of them in small letters.
    start: String,
    parts: Vec<String>,
}

impl Place {
    /// Reads a path as its first characters tell: `/` of POSIX, a drive, or a share of Windows.
    fn read(path: &str) -> Option<Self> {
        if path.contains(char::is_control) {
            return None;
        }
        let long = path.strip_prefix(r"\\?\");
        let path = long.unwrap_or(path);
        let share = match long {
            Some(path) => path.strip_prefix(r"UNC\"),
            None => path.strip_prefix(r"\\"),
        };
        let mut place = Self {
            start: String::new(),
            parts: Vec::new(),
        };
        if let Some(share) = share {
            let mut names = share.splitn(3, ['/', '\\']);
            let (host, name) = (names.next()?, names.next()?);
            // `\\.\` leads to devices.
            if matches!(host, "" | "." | "?") || name.is_empty() {
                return None;
            }
            place.start = format!(r"\\{host}\{name}").to_lowercase();
            place.enter(names.next().unwrap_or_default());
        } else if let Some(rest) = drive(path) {
            place.start = path[..2].to_ascii_lowercase();
            place.enter(rest);
        } else {
            place.enter(path.strip_prefix('/')?);
        }
        Some(place)
    }

    fn is_windows(&self) -> bool {
        !self.start.is_empty()
    }

    fn separators(&self) -> &'static [char] {
        separators(self.is_windows())
    }

    /// Follows a relative path. There is nothing above the start.
    fn enter(&mut self, path: &str) {
        for part in path.split(self.separators()) {
            match part {
                "" | "." => {}
                ".." => {
                    self.parts.pop();
                }
                part => self.parts.push(part.to_owned()),
            }
        }
    }

    /// The parts below another place.
    fn below(&self, above: &Self) -> Option<&[String]> {
        let same = self.start == above.start;
        same.then(|| below(&self.parts, &above.parts, self.is_windows()))?
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let separator = if self.is_windows() { r"\" } else { "/" };
        write!(
            out,
            "{}{separator}{}",
            self.start,
            self.parts.join(separator)
        )
    }
}

fn separators(windows: bool) -> &'static [char] {
    if windows { &['/', '\\'] } else { &['/'] }
}

/// What follows the drive in `C:\work` or `C:/work`. `C:work` is relative.
fn drive(path: &str) -> Option<&str> {
    let bytes = path.as_bytes();
    let found = bytes.first()?.is_ascii_alphabetic()
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'/' | b'\\'));
    found.then(|| &path[2..])
}

/// The parts of `path` below `above`, compared one whole part after another. Windows does not
/// tell capital letters from small ones.
fn below<'p>(path: &'p [String], above: &[String], windows: bool) -> Option<&'p [String]> {
    let same = |a: &String, b: &String| a == b || windows && a.to_lowercase() == b.to_lowercase();
    let covers = path.len() >= above.len() && path.iter().zip(above).all(|(a, b)| same(a, b));
    covers.then(|| &path[above.len()..])
}

/// The parts of a path in the project. None when it leads out.
fn inside(path: &str, windows: bool) -> Option<Vec<String>> {
    if path.contains(char::is_control) || path.starts_with(separators(windows)) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split(separators(windows)) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part.to_owned()),
        }
    }
    Some(parts)
}

fn joined(parts: &[String]) -> String {
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

/// Whether a path is absolute in some target.
pub(crate) fn is_absolute(path: &str) -> bool {
    Place::read(path).is_some()
}

/// Joins a relative path to an absolute one.
pub(crate) fn join(directory: &str, path: &str) -> Option<String> {
    let mut place = Place::read(directory)?;
    if path.starts_with(place.separators()) || path.contains(char::is_control) {
        return None;
    }
    place.enter(path);
    Some(place.to_string())
}

/// Whether two pairs speak of the same directory, here or there. Then only one of them can be
/// right, and it is the one that a person wrote.
pub(crate) fn same_directory(one: &PathPair, other: &PathPair) -> bool {
    let project = |pair: &PathPair| inside(&pair.project, false);
    let target = |pair: &PathPair| Place::read(&pair.target);
    project(one) == project(other)
        || target(one).is_some_and(|place| {
            let covers = |other: Place| place.below(&other).is_some_and(<[String]>::is_empty);
            target(other).is_some_and(covers)
        })
}

/// The pairs that a person wrote, and of the others those about other directories.
pub(crate) fn settled(own: &[PathPair], found: &[PathPair]) -> Vec<PathPair> {
    let own = own.iter().filter(|pair| pair.origin.is_empty());
    let mut pairs: Vec<PathPair> = own.cloned().collect();
    let written = pairs.len();
    for pair in found {
        let mut wrote = pairs[..written].iter();
        if !wrote.any(|own| same_directory(own, pair)) {
            pairs.push(pair.clone());
        }
    }
    pairs
}

/// Leads from paths of one place to the files of the project, and back. The pair closest to a
/// path decides, and of two such pairs the first one.
#[derive(Clone, Debug)]
pub(crate) struct PathMap {
    /// Where the project is on this computer.
    root: Option<Place>,
    pairs: Vec<(Vec<String>, Place)>,
}

impl PathMap {
    /// With the pairs of a target, see [`settled`]. A pair that leads out of the project or is not
    /// absolute there is left out.
    pub(crate) fn new(root: &Path, pairs: &[PathPair]) -> Self {
        let read =
            |pair: &PathPair| Some((inside(&pair.project, false)?, Place::read(&pair.target)?));
        Self {
            root: root.to_str().and_then(Place::read),
            pairs: pairs.iter().filter_map(read).collect(),
        }
    }

    /// For programs on this computer.
    pub(crate) fn here(root: &Path) -> Self {
        let root = root.to_str().and_then(Place::read);
        Self {
            pairs: root.iter().map(|root| (Vec::new(), root.clone())).collect(),
            root,
        }
    }

    /// The path in the project, with `/`, of an absolute path in the target. None when no pair
    /// covers it.
    pub(crate) fn to_project(&self, path: &str) -> Option<String> {
        let place = Place::read(path)?;
        self.covered(&place).or_else(|| {
            // Programs of Windows also write shares with `/`, which looks like a path of POSIX.
            let share = path.strip_prefix("//")?;
            self.covered(&Place::read(&format!(r"\\{share}"))?)
        })
    }

    fn covered(&self, place: &Place) -> Option<String> {
        let (_, project, rest) = closest(self.pairs.iter().filter_map(|(project, target)| {
            Some((target.parts.len(), project, place.below(target)?))
        }))?;
        Some(joined(&[project, rest].concat()))
    }

    /// The path in the target of a file or directory of the project, which is relative to the
    /// project or absolute on this computer. None when no pair covers it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "test explorers and debuggers name files to a target"
        )
    )]
    pub(crate) fn to_target(&self, file: &Path) -> Option<String> {
        self.there(file.to_str()?)
    }

    /// The same for a path as a text.
    pub(crate) fn there(&self, file: &str) -> Option<String> {
        let windows = self.root.as_ref().is_some_and(Place::is_windows);
        let parts = match Place::read(file) {
            Some(place) => place.below(self.root.as_ref()?)?.to_vec(),
            None => inside(file, windows)?,
        };
        let (_, target, rest) = closest(self.pairs.iter().filter_map(|(project, target)| {
            Some((project.len(), target, below(&parts, project, windows)?))
        }))?;
        let mut place = target.clone();
        place.parts.extend_from_slice(rest);
        Some(place.to_string())
    }
}

/// The first of the deepest ones.
fn closest<A, B>(found: impl Iterator<Item = (usize, A, B)>) -> Option<(usize, A, B)> {
    found.reduce(|best, next| if next.0 > best.0 { next } else { best })
}

/// The path in the project of `path`, which is relative to a directory of the project. None when
/// it leads out.
pub(crate) fn relative(directory: &str, path: &str) -> Option<String> {
    let windows = cfg!(windows);
    if path.starts_with(separators(windows)) {
        return None;
    }
    inside(&format!("{directory}/{path}"), windows).map(|parts| joined(&parts))
}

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

#[cfg(test)]
mod tests;
