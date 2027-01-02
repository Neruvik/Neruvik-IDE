//! Discovery results for framework tasks. The worker describes tasks for the IDE to run.
use neruvik_plugin_api::Identity;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PLUGIN: &str = "neruvik-framework";
pub const DISCOVER: &str = "framework/discover";
pub const CAPABILITY: &str = "neruvik.framework.v1";

pub fn identity() -> Identity {
    Identity {
        id: "neruvik.framework".into(),
        protocol_version: neruvik_plugin_api::VERSION,
        capabilities: vec![CAPABILITY.into()],
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Symfony,
    Vercube,
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Symfony => "symfony",
            Self::Vercube => "vercube",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Symfony => "Symfony",
            Self::Vercube => "Vercube",
        }
    }
}

/// The package managers whose `package.json` scripts Neruvik runs.
pub const PACKAGE_MANAGERS: [&str; 4] = ["pnpm", "yarn", "bun", "npm"];

/// The package manager of the project in `directory`: the one that `packageManager` of its
/// `package.json` declares, else the one whose lock file is there (pnpm, Yarn, Bun, npm, in this
/// order), else npm. npm comes last because a `package-lock.json` is often left behind.
pub fn package_manager(declared: Option<&str>, directory: &Path) -> &'static str {
    let declared = declared.map(|value| value.split_once('@').map_or(value, |(name, _)| name));
    let locks = [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("package-lock.json", "npm"),
        ("npm-shrinkwrap.json", "npm"),
    ];
    PACKAGE_MANAGERS
        .into_iter()
        .find(|name| declared == Some(name))
        .or_else(|| {
            locks
                .into_iter()
                .find(|(file, _)| directory.join(file).is_file())
                .map(|(_, name)| name)
        })
        .unwrap_or("npm")
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Task {
    pub label: String,
    pub args: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Detected {
    pub kind: Kind,
    pub directory: PathBuf,
    pub tasks: Vec<Task>,
}
