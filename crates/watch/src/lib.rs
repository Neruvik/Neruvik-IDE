//! What the IDE and the file watching worker say to each other.
//!
//! The IDE starts a watch and then asks for the next changes, one request at a time. The
//! worker answers once something changed, so a request can stay open for hours.
mod exclusions;

pub use exclusions::{Exclusions, matches_pattern};
use neruvik_plugin_api::Identity;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

pub const PLUGIN: &str = "neruvik-watch";
pub const CAPABILITY: &str = "neruvik.watch.v1";
/// Takes [`Start`] and gives [`Started`]. It replaces the watch before it.
pub const START: &str = "watch/start";
/// Takes the number of a watch and gives its next [`Changes`].
pub const NEXT: &str = "watch/next";

pub fn identity() -> Identity {
    Identity {
        id: "neruvik.watch".into(),
        protocol_version: neruvik_plugin_api::VERSION,
        capabilities: vec![CAPABILITY.into()],
    }
}

/// What to watch.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Start {
    /// A number the IDE picks, to tell the changes of one watch from another's.
    pub watch: u64,
    pub root: PathBuf,
    pub skipped: Skipped,
}

/// What nothing is reported from.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Skipped {
    /// Names skipped wherever they are, such as `.git`.
    pub names: Vec<String>,
    pub exclusions: Exclusions,
}

impl Skipped {
    /// Whether a path relative to the root is skipped or inside a skipped directory.
    pub fn holds(&self, path: &Path) -> bool {
        self.exclusions.holds(path)
            || path.components().any(|part| match part {
                Component::Normal(part) => self.names.iter().any(|name| part == name.as_str()),
                _ => false,
            })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Started {
    /// The system refused to watch all of the project: its limit is used up.
    pub limited: bool,
}

/// What is at a path that changed.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Entry {
    File,
    Directory,
    /// Nothing a project lists: what was there is gone, or it is a link.
    Gone,
}

/// What changed since the changes before. Paths are relative to the root.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Changes {
    pub entries: BTreeMap<PathBuf, Entry>,
    /// Old and new paths, where the system tells them both.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Some changes are not listed: the project has to be read again.
    pub rescan: bool,
    pub limited: bool,
    /// Another watch took over, and this one has nothing more to say.
    pub ended: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_directories_hold_everything_below_them() {
        let skipped = Skipped {
            names: vec![".git".into(), "target".into()],
            exclusions: Exclusions {
                paths: vec!["docs/old".into()],
                patterns: vec!["*.log".into()],
            },
        };
        for path in [
            ".git",
            ".git/HEAD",
            "crates/a/target/debug",
            "docs/old/a.md",
            "logs/today.log",
        ] {
            assert!(skipped.holds(Path::new(path)), "{path}");
        }
        for path in ["src/lib.rs", ".github/ci.yml", "docs/older/a.md", "targets"] {
            assert!(!skipped.holds(Path::new(path)), "{path}");
        }
    }
}
