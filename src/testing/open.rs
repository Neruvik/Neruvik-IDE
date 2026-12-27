//! Finds the file and line of a test. It reads files, so it is for a thread of its own.

use super::Case;
use super::explorer::near;
use super::php::{self, Class};
use super::runner::Runner;
use crate::run_targets::paths::existing;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// More parents than any class has.
const MOST_PARENTS: usize = 32;

/// The test to look for.
pub(super) struct Sought {
    pub root: PathBuf,
    /// The files of the project.
    pub files: Vec<PathBuf>,
    pub runner: Runner,
    pub case: Case,
    /// The path in the project of the file that the runner told.
    pub file: Option<String>,
}

impl Sought {
    pub(super) fn find(&self) -> Option<(PathBuf, usize)> {
        if let Some(found) = self.in_named_file() {
            Some(found)
        } else if self.runner.kit().extension() == "php" {
            self.php()
        } else {
            self.by_name()
        }
    }

    /// A scenario or a Cept, which is found by its file and not by a class.
    fn in_named_file(&self) -> Option<(PathBuf, usize)> {
        let file = self.file.as_ref()?;
        let path = Path::new(file);
        if file.ends_with("Cept.php") {
            existing(&self.root, file)?;
            return Some((path.to_path_buf(), 0));
        }
        if !file.ends_with(".feature") {
            return None;
        }
        let text = std::fs::read_to_string(existing(&self.root, file)?).ok()?;
        let spots = self.runner.kit().spots(path, &text).into_iter();
        let line = { spots }.find(|spot| spot.name == self.case.name());
        Some((path.to_path_buf(), line.map_or(0, |spot| spot.line)))
    }

    fn of_runner(&self) -> impl Iterator<Item = &PathBuf> {
        let extension = self.runner.kit().extension();
        self.files
            .iter()
            .filter(move |path| path.extension().is_some_and(|found| found == extension))
    }

    /// A function with this name, in files whose path matches the module or file first.
    fn by_name(&self) -> Option<(PathBuf, usize)> {
        let mut files: Vec<_> = self.of_runner().collect();
        files.sort_by_cached_key(|path| std::cmp::Reverse(near(self.runner, &self.case, path)));
        // An example in the documentation has no function, but tells its line.
        let line = self.case.name().rsplit_once("(line ");
        let line = line.and_then(|(_, line)| line.strip_suffix(')')?.parse::<usize>().ok());
        if let Some(line) = line {
            let file = files.first()?;
            return Some(((*file).clone(), line.saturating_sub(1)));
        }
        files.into_iter().find_map(|path| {
            let text = std::fs::read_to_string(self.root.join(path)).ok()?;
            let spots = self.runner.kit().spots(path, &text);
            let spot = spots
                .into_iter()
                .find(|spot| spot.name == self.case.name())?;
            Some((path.clone(), spot.line))
        })
    }

    /// The method in the class, in one of its traits or in a class above it, and otherwise the
    /// class.
    fn php(&self) -> Option<(PathBuf, usize)> {
        let told = self.file.as_ref().and_then(|file| {
            existing(&self.root, file)?;
            self.class_in(Path::new(file), self.case.group())
        });
        let (file, class) = told.or_else(|| self.class(self.case.group()))?;
        let start = (file.clone(), class.line);
        let mut seen = HashSet::new();
        let mut left = vec![(file, class)];
        while let Some((file, class)) = left.pop() {
            if let Some(method) = class.methods.iter().find(|it| it.name == self.case.name()) {
                return Some((file, method.line));
            }
            for name in class.parent.iter().chain(class.traits.iter().rev()) {
                if seen.len() < MOST_PARENTS && seen.insert(name.clone()) {
                    let same = self.class_in(&file, name);
                    left.extend(same.or_else(|| self.class(name)));
                }
            }
        }
        Some(start)
    }

    /// The class with this full name, in a file that is named like it.
    fn class(&self, name: &str) -> Option<(PathBuf, Class)> {
        let short = php::short(name);
        self.of_runner()
            .filter(|path| path.file_stem().is_some_and(|stem| stem == short))
            .find_map(|path| self.class_in(path, name))
    }

    fn class_in(&self, path: &Path, name: &str) -> Option<(PathBuf, Class)> {
        let text = std::fs::read_to_string(self.root.join(path)).ok()?;
        let mut classes = php::classes(&text).into_iter();
        let class = classes.find(|class| class.name.eq_ignore_ascii_case(name))?;
        Some((path.to_path_buf(), class))
    }
}
