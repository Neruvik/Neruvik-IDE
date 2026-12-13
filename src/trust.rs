//! What the person allowed in each project, kept in their own settings folder.
//!
//! A cloned repository can ship any `.neruvik/config.json` or `.claude/settings.json`,
//! so nothing that widens the agent's permissions is read from the project itself:
//! the "always allow" rules and the decision to load the project's Claude settings
//! live here, keyed by the project's root.

use crate::workspace;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// Project files that configure the Claude agent: permissions, MCP servers, environment.
const CLAUDE_FILES: [&str; 3] = [
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".mcp.json",
];

/// The person's decisions for one project.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Project {
    /// Permission rules the person allowed for good, such as `Bash(git commit:*)`.
    pub agent_allow: Vec<String>,
    /// Load the project's `.claude` settings and `.mcp.json` into the agent.
    pub claude_settings: bool,
    /// Run the scripts of the project's `.http` files.
    pub http_scripts: bool,
    /// Additional Elasticsearch roots, scoped to this project and environment.
    pub elastic_ca: BTreeMap<String, ElasticCa>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ElasticCa {
    pub origin: String,
    pub path: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct Store {
    projects: BTreeMap<String, Project>,
}

/// Where the decisions are kept, next to the recent projects.
pub fn path() -> Option<PathBuf> {
    workspace::recent_path().map(|recent| recent.with_file_name("trust.json"))
}

fn key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

/// The decisions for `root`; nothing allowed when none were made or the file is unreadable.
pub fn load(store: Option<&Path>, root: &Path) -> Project {
    store
        .and_then(|store| workspace::read_json::<Store>(store).ok())
        .and_then(|mut store| store.projects.remove(&key(root)))
        .unwrap_or_default()
}

/// Keep the decisions for `root`, leaving the other projects as they are.
pub fn save(store: &Path, root: &Path, project: &Project) -> io::Result<()> {
    let mut all: Store = workspace::read_json(store)?;
    all.projects.insert(key(root), project.clone());
    workspace::write_json(store, &all)
}

/// Whether the project has Claude settings that the agent skips until it is trusted.
pub fn has_claude_settings(root: &Path) -> bool {
    CLAUDE_FILES.iter().any(|file| root.join(file).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions_are_kept_per_project() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = dir.path().join("trust.json");
        let first = Path::new("/projects/first");
        let second = Path::new("/projects/second");
        let decided = Project {
            agent_allow: vec!["Bash(git commit:*)".into()],
            claude_settings: true,
            ..Project::default()
        };
        save(&store, first, &decided)?;
        save(&store, second, &Project::default())?;
        assert_eq!(load(Some(&store), first), decided);
        assert_eq!(load(Some(&store), second), Project::default());
        assert_eq!(
            load(Some(&store), Path::new("/projects/other")),
            Project::default()
        );
        Ok(())
    }

    #[test]
    fn a_missing_store_allows_nothing() {
        assert_eq!(load(None, Path::new("/x")), Project::default());
    }

    #[test]
    fn claude_settings_are_found() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(!has_claude_settings(dir.path()));
        std::fs::write(dir.path().join(".mcp.json"), "{}")?;
        assert!(has_claude_settings(dir.path()));
        Ok(())
    }
}
