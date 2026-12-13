//! What a person can set for the HTTP client in Settings › HTTP.

use super::network::ProxyMode;
use serde::{Deserialize, Serialize};

/// How many exchanges the history keeps unless the settings say otherwise.
pub const DEFAULT_HISTORY_LIMIT: usize = 200;

/// The most the history limit can be.
pub const MAX_HISTORY_LIMIT: usize = 5000;

/// The settings of the HTTP client, saved with the other preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub proxy_mode: ProxyMode,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub proxy_user: String,
    /// How many exchanges the history keeps; the oldest ones go first.
    pub history_limit: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            proxy_mode: ProxyMode::System,
            proxy_host: String::new(),
            proxy_port: 8080,
            proxy_user: String::new(),
            history_limit: DEFAULT_HISTORY_LIMIT,
        }
    }
}

impl Settings {
    /// The history limit within what is sensible.
    pub fn limit(&self) -> usize {
        self.history_limit.clamp(1, MAX_HISTORY_LIMIT)
    }
}
