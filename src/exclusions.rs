//! What the person leaves out of the project: adding and removing files, directories and
//! patterns, and what they led to when the project was last read.

use crate::{App, Context};
use neruvik::{HIDDEN_DIRECTORIES, Scan};
use neruvik_watch::Exclusions;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Component, Path, PathBuf};

/// One line of the list of exclusions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Exclusion {
    /// A file or a directory, relative to the project.
    Path(PathBuf),
    Pattern(String),
}

/// A change to the list that the settings asked for.
#[derive(Debug)]
pub(crate) enum Change {
    Add(Exclusion),
    Remove(Exclusion),
}

/// Why a typed exclusion is not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    OutsideProject,
    WholeProject,
    AlwaysSkipped,
    Listed,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            Self::OutsideProject => t!("exclusions.error.outside"),
            Self::WholeProject => t!("exclusions.error.everything"),
            Self::AlwaysSkipped => t!("exclusions.error.always_skipped"),
            Self::Listed => t!("exclusions.error.listed"),
        })
    }
}

/// The field of the settings in which an exclusion is typed.
#[derive(Default)]
pub(crate) struct Form {
    pub(crate) text: String,
    pub(crate) refusal: Option<Refusal>,
    /// Wait for the operation on the disk that is running to end.
    waiting: VecDeque<Change>,
}

/// What is at an excluded path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Directory,
    File,
    Missing,
}

/// What the exclusions led to when the project was read.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub(crate) paths: BTreeMap<PathBuf, Kind>,
    /// How many entries of the tree each pattern left out. What is in an excluded directory is
    /// not counted.
    pub(crate) patterns: BTreeMap<String, usize>,
}

impl Found {
    pub(crate) fn new(root: &Path, exclusions: &Exclusions, scan: &Scan) -> Self {
        let kind = |path: &PathBuf| {
            let full = root.join(path);
            if full.is_dir() {
                Kind::Directory
            } else if full.exists() {
                Kind::File
            } else {
                Kind::Missing
            }
        };
        let excluded: Vec<&PathBuf> = scan
            .directories
            .iter()
            .filter(|directory| directory.excluded)
            .map(|directory| &directory.path)
            .chain(&scan.excluded_files)
            .collect();
        let matching = |pattern: &String| {
            excluded
                .iter()
                .filter(|path| neruvik_watch::matches_pattern(pattern, path))
                .count()
        };
        Self {
            paths: exclusions
                .paths
                .iter()
                .map(|path| (path.clone(), kind(path)))
                .collect(),
            patterns: exclusions
                .patterns
                .iter()
                .map(|pattern| (pattern.clone(), matching(pattern)))
                .collect(),
        }
    }
}

/// Reads what the person typed: a pattern when it has `*` or `?`, a path otherwise.
fn parse(text: &str, root: &Path) -> Result<Exclusion, Refusal> {
    let text = text.trim();
    if text.contains(['*', '?']) {
        // Patterns are kept with the same separator on every system.
        let slashed = if cfg!(windows) {
            text.replace('\\', "/")
        } else {
            text.to_owned()
        };
        let pattern = slashed.trim_start_matches("./").trim_end_matches('/');
        let mut parts = pattern.split('/').filter(|part| !part.is_empty());
        if parts.clone().any(|part| part == "..") {
            return Err(Refusal::OutsideProject);
        }
        if parts.all(|part| part.chars().all(|letter| letter == '*')) {
            return Err(Refusal::WholeProject);
        }
        return Ok(Exclusion::Pattern(pattern.to_owned()));
    }
    let typed = Path::new(text);
    let relative = if typed.is_absolute() {
        typed
            .strip_prefix(root)
            .map_err(|_| Refusal::OutsideProject)?
    } else {
        typed
    };
    let mut path = PathBuf::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => {
                if HIDDEN_DIRECTORIES.iter().any(|hidden| name == *hidden) {
                    return Err(Refusal::AlwaysSkipped);
                }
                path.push(name);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Refusal::OutsideProject);
            }
        }
    }
    if path.as_os_str().is_empty() {
        return Err(Refusal::WholeProject);
    }
    Ok(Exclusion::Path(path))
}

impl App {
    /// Adds what is typed in the settings, or says why it cannot be excluded.
    pub(crate) fn add_typed_exclusion(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if self.exclusion_form.text.trim().is_empty() {
            return;
        }
        let listed = |exclusion: &Exclusion| match exclusion {
            Exclusion::Path(path) => workspace.settings.excluded_paths.contains(path),
            Exclusion::Pattern(pattern) => workspace.settings.excluded_patterns.contains(pattern),
        };
        match parse(&self.exclusion_form.text, workspace.root()) {
            Ok(exclusion) if listed(&exclusion) => {
                self.exclusion_form.refusal = Some(Refusal::Listed);
            }
            Ok(exclusion) => {
                self.exclusion_form.text.clear();
                self.exclusion_form.refusal = None;
                self.change_exclusions(Change::Add(exclusion), ctx);
            }
            Err(refusal) => self.exclusion_form.refusal = Some(refusal),
        }
    }

    /// Changes the list and saves it. One change to the disk runs at a time, so this one waits
    /// while another is running.
    pub(crate) fn change_exclusions(&mut self, change: Change, ctx: &Context) {
        if self.tree_busy() {
            self.exclusion_form.waiting.push_back(change);
            return;
        }
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let settings = &mut workspace.settings;
        match change {
            Change::Add(Exclusion::Path(path)) => insert(&mut settings.excluded_paths, path),
            Change::Add(Exclusion::Pattern(pattern)) => {
                insert(&mut settings.excluded_patterns, pattern);
            }
            Change::Remove(Exclusion::Path(path)) => {
                settings.excluded_paths.retain(|listed| *listed != path);
            }
            Change::Remove(Exclusion::Pattern(pattern)) => {
                settings
                    .excluded_patterns
                    .retain(|listed| *listed != pattern);
            }
        }
        self.start_watch(ctx);
        self.save_exclusions(ctx);
    }

    /// Makes the change that waited, once nothing else changes the disk.
    pub(crate) fn poll_exclusions(&mut self, ctx: &Context) {
        if !self.tree_busy()
            && let Some(change) = self.exclusion_form.waiting.pop_front()
        {
            self.change_exclusions(change, ctx);
        }
    }

    /// Marks an entry of the tree as excluded, or no longer. One that a pattern leaves out stays
    /// excluded, so the list is shown with the pattern's name.
    pub(crate) fn set_excluded(&mut self, path: &Path, excluded: bool, ctx: &Context) {
        let exclusion = Exclusion::Path(path.to_path_buf());
        if excluded {
            self.change_exclusions(Change::Add(exclusion), ctx);
            return;
        }
        let Some(settings) = self.workspace.as_ref().map(|workspace| &workspace.settings) else {
            return;
        };
        let listed = settings.excluded_paths.iter().any(|entry| entry == path);
        let pattern = settings
            .exclusions()
            .pattern_for(path)
            .map(ToOwned::to_owned);
        if listed {
            self.change_exclusions(Change::Remove(exclusion), ctx);
        }
        if let Some(pattern) = pattern {
            self.open_preferences(crate::preferences::Page::Exclusions);
            self.status = t!("exclusions.by_pattern", pattern = pattern).into_owned();
        }
    }
}

/// Puts an item in a sorted list, once.
fn insert<T: Ord>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
        list.sort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_is_a_path_or_a_pattern_of_the_project() {
        let root = std::env::temp_dir().join("project");
        let parse = |text: &str| parse(text, &root);
        let path = |path: &str| Ok(Exclusion::Path(path.into()));
        let pattern = |pattern: &str| Ok(Exclusion::Pattern(pattern.into()));
        assert_eq!(parse(" docs/old/ "), path("docs/old"));
        assert_eq!(parse("./app/[id].tsx"), path("app/[id].tsx"));
        let inside = root.join("dist");
        assert_eq!(parse(&inside.to_string_lossy()), path("dist"));
        assert_eq!(parse("*.log"), pattern("*.log"));
        assert_eq!(parse("./gen*/"), pattern("gen*"));
        assert_eq!(parse("/*.md"), pattern("/*.md"));
        for (text, refusal) in [
            ("../other", Refusal::OutsideProject),
            ("a/../../b", Refusal::OutsideProject),
            ("../*.log", Refusal::OutsideProject),
            (".", Refusal::WholeProject),
            ("*", Refusal::WholeProject),
            ("**/*", Refusal::WholeProject),
            ("web/node_modules", Refusal::AlwaysSkipped),
        ] {
            assert_eq!(parse(text), Err(refusal), "{text}");
        }
        let outside = std::env::temp_dir().join("elsewhere");
        assert_eq!(
            parse(&outside.to_string_lossy()),
            Err(Refusal::OutsideProject)
        );
    }
}
