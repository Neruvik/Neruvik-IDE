//! What a person can set for the HTTP client in Settings › HTTP.

use super::network::ProxyMode;
use serde::{Deserialize, Serialize};

/// How many exchanges the history keeps unless the settings say otherwise.
pub const DEFAULT_HISTORY_LIMIT: usize = 200;

/// How long a script may compute, in seconds, unless the settings say otherwise.
pub const DEFAULT_SCRIPT_TIME_LIMIT: u64 = 5;

/// How many megabytes the history keeps unless the settings say otherwise.
pub const DEFAULT_HISTORY_MEGABYTES: u64 = 1024;

/// The most the history size limit can be, in megabytes.
pub const MAX_HISTORY_MEGABYTES: u64 = 1_000_000;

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
    /// How many megabytes the saved exchanges, response files included, may take together;
    /// 0 for no limit. The oldest ones go first.
    pub history_megabytes: u64,
    /// How many seconds one script may compute before it is stopped.
    pub script_time_limit: u64,
    /// How wide the entry beside the list of the history is, in points; none until it is changed.
    pub history_detail: Option<u16>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            proxy_mode: ProxyMode::System,
            proxy_host: String::new(),
            proxy_port: 8080,
            proxy_user: String::new(),
            history_limit: DEFAULT_HISTORY_LIMIT,
            history_megabytes: DEFAULT_HISTORY_MEGABYTES,
            script_time_limit: DEFAULT_SCRIPT_TIME_LIMIT,
            history_detail: None,
        }
    }
}

impl Settings {
    /// The history limit within what is sensible.
    pub fn limit(&self) -> usize {
        self.history_limit.clamp(1, MAX_HISTORY_LIMIT)
    }

    /// What the history keeps: the count and the size of the settings.
    pub fn retention(&self) -> super::har::Retention {
        super::har::Retention {
            entries: self.limit(),
            bytes: self.history_megabytes.min(MAX_HISTORY_MEGABYTES) * 1024 * 1024,
        }
    }

    /// What a script may use up: the time of the settings, and the default memory and delays.
    pub fn script_limits(&self) -> super::script::Limits {
        super::script::Limits {
            time_ms: self.script_time_limit.clamp(1, 60) * 1000,
            ..super::script::Limits::default()
        }
    }
}
