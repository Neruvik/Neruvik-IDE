//! What the person leaves out of a project: paths, and patterns that paths match.
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The files and directories the person excluded.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Exclusions {
    /// Files and directories relative to the root.
    pub paths: Vec<PathBuf>,
    /// Patterns, as [`matches_pattern`] reads them.
    pub patterns: Vec<String>,
}

impl Exclusions {
    /// Whether a path relative to the root is itself excluded. What is inside an excluded
    /// directory is not looked at: see [`Exclusions::holds`].
    pub fn names(&self, path: &Path) -> bool {
        self.paths.iter().any(|excluded| excluded == path) || self.pattern_for(path).is_some()
    }

    /// Whether a path relative to the root is excluded or inside an excluded directory.
    pub fn holds(&self, path: &Path) -> bool {
        self.outermost(path).is_some()
    }

    /// The highest excluded entry on the way to `path`, which may be `path`.
    pub fn outermost<'path>(&self, path: &'path Path) -> Option<&'path Path> {
        path.ancestors()
            .filter(|entry| !entry.as_os_str().is_empty() && self.names(entry))
            .last()
    }

    /// The first pattern that matches the path itself.
    pub fn pattern_for(&self, path: &Path) -> Option<&str> {
        self.patterns
            .iter()
            .map(String::as_str)
            .find(|pattern| matches_pattern(pattern, path))
    }
}

/// Whether a path relative to the root matches the pattern.
///
/// `*` stands for any characters of a name, `?` for one, and a part that is `**` for any
/// number of directories, none included. A pattern without a slash matches names in every
/// directory; one with a slash starts at the root, so `dist/**` matches `dist` too. Every other
/// character stands for itself, and the case of letters matters.
pub fn matches_pattern(pattern: &str, path: &Path) -> bool {
    let names: Vec<&OsStr> = path.iter().collect();
    if pattern.contains('/') {
        let parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
        !parts.is_empty() && parts_match(&parts, &names)
    } else {
        names
            .last()
            .is_some_and(|name| wildcard(pattern, &name.to_string_lossy()))
    }
}

fn parts_match(parts: &[&str], names: &[&OsStr]) -> bool {
    // As in `wildcard`, only the last `**` has to be tried again.
    matches_with(
        parts,
        names,
        |part| *part == "**",
        |part, name| wildcard(part, &name.to_string_lossy()),
    )
}

/// Whether a name matches one part of a pattern.
fn wildcard(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    matches_with(
        &pattern,
        &name,
        |part| *part == '*',
        |part, letter| *part == '?' || part == letter,
    )
}

/// Matches items against parts, where a part that is `many` takes any number of items. Goes back
/// only to the last such part, so the time stays within the product of the two lengths.
fn matches_with<P, T>(
    parts: &[P],
    items: &[T],
    many: impl Fn(&P) -> bool,
    one: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut part, mut item) = (0, 0);
    // The part after the last `many`, and the first item that `many` has not taken.
    let mut retry = None;
    while item < items.len() {
        if parts.get(part).is_some_and(&many) {
            part += 1;
            retry = Some((part, item));
        } else if parts.get(part).is_some_and(|part| one(part, &items[item])) {
            part += 1;
            item += 1;
        } else if let Some((after, taken)) = retry {
            part = after;
            item = taken + 1;
            retry = Some((after, item));
        } else {
            return false;
        }
    }
    parts[part..].iter().all(many)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_names_anywhere_and_paths_from_the_root() {
        for (pattern, path, expected) in [
            ("*.log", "a.log", true),
            ("*.log", "deep/down/a.log", true),
            ("*.log", "a.log.txt", false),
            ("*.log", "a.LOG", false),
            ("a?c", "x/abc", true),
            ("a?c", "ac", false),
            ("*a*b*", "xaayb", true),
            ("*a*b*", "xb", false),
            ("dist/**", "dist", true),
            ("dist/**", "dist/js/app.js", true),
            ("dist/**", "web/dist", false),
            ("**/dist", "dist", true),
            ("**/dist", "web/dist", true),
            ("crates/*/snapshots/**", "crates/ui/snapshots", true),
            ("crates/*/snapshots/**", "crates/snapshots", false),
            ("src/**/gen/*.rs", "src/gen/a.rs", true),
            ("src/**/gen/*.rs", "src/a/gen/b/gen/a.rs", true),
            ("src/**/gen/*.rs", "src/a/gen/b/a.rs", false),
            ("/*.md", "README.md", true),
            ("/*.md", "docs/a.md", false),
            ("docs/*", "docs/a/b.md", false),
            ("page-*[id].tsx", "app/page-1[id].tsx", true),
            ("ż*ć", "żółć", true),
            ("/", "a", false),
        ] {
            assert_eq!(
                matches_pattern(pattern, Path::new(path)),
                expected,
                "{pattern} against {path}"
            );
        }
    }

    #[test]
    fn exclusions_hold_what_is_below_them() {
        let exclusions = Exclusions {
            paths: vec!["docs/old".into(), "src/seed.sql".into()],
            patterns: vec!["*.tmp".into()],
        };
        for path in ["docs/old", "docs/old/a.md", "src/seed.sql", "x.tmp/deep/a"] {
            assert!(exclusions.holds(Path::new(path)), "{path}");
        }
        for path in ["docs", "docs/older", "src/seed.sql2", ""] {
            assert!(!exclusions.holds(Path::new(path)), "{path}");
        }
        assert!(!exclusions.names(Path::new("docs/old/a.md")));
        assert_eq!(
            exclusions.outermost(Path::new("docs/old/b.tmp/c")),
            Some(Path::new("docs/old"))
        );
        assert_eq!(exclusions.pattern_for(Path::new("a/b.tmp")), Some("*.tmp"));
    }
}
