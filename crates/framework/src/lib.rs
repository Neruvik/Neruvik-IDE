//! Discovery results for framework tasks. The worker describes tasks for the IDE to run.
use neruvik_plugin_api::Identity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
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

#[derive(Deserialize, Serialize)]
pub struct Task {
    pub label: String,
    pub args: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub struct Detected {
    pub kind: Kind,
    pub directory: PathBuf,
    pub tasks: Vec<Task>,
}
