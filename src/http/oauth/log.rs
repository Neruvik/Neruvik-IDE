//! The authentication log: each step of a flow, without a secret in it.

use super::super::history;
use std::{
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

/// What a URL's query keeps to itself.
const SECRET_PARAMETERS: [&str; 9] = [
    "code",
    "code_challenge",
    "code_verifier",
    "client_secret",
    "access_token",
    "refresh_token",
    "device_code",
    "password",
    "id_token",
];

/// One step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The local time, `11:31:02`.
    pub at: String,
    pub ok: bool,
    pub title: String,
    pub detail: String,
}

/// The events of one flow, and the secrets that must not appear in them.
#[derive(Default)]
pub struct Log {
    events: Mutex<Vec<Event>>,
    secrets: Mutex<Vec<String>>,
}

impl Log {
    /// Adds a value to hide wherever it appears in a detail.
    pub fn hide(&self, secret: &str) {
        if secret.len() >= 4
            && let Ok(mut secrets) = self.secrets.lock()
        {
            secrets.push(secret.to_owned());
        }
    }

    /// Adds a step. `detail` is shown with the secrets and the secret parameters of any URL
    /// in it replaced by `***`.
    pub fn add(&self, ok: bool, title: impl Into<String>, detail: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let (_, _, _, hour, minute, second) = history::local_time(now);
        let event = Event {
            at: format!("{hour:02}:{minute:02}:{second:02}"),
            ok,
            title: title.into(),
            detail: self.mask(detail),
        };
        if let Ok(mut events) = self.events.lock() {
            events.push(event);
        }
    }

    fn mask(&self, text: &str) -> String {
        let mut masked = mask_query(text);
        if let Ok(secrets) = self.secrets.lock() {
            for secret in secrets.iter() {
                masked = masked.replace(secret.as_str(), "***");
            }
        }
        masked
    }

    /// The steps so far.
    pub fn events(&self) -> Vec<Event> {
        self.events.lock().map_or_default(|events| events.clone())
    }
}

/// `a?code=1&x=2` as `a?code=***&x=2`.
pub fn mask_query(text: &str) -> String {
    let Some((head, query)) = text.split_once('?') else {
        return text.to_owned();
    };
    let (query, tail) = query
        .find(char::is_whitespace)
        .map_or((query, ""), |at| query.split_at(at));
    let masked: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, _)) if SECRET_PARAMETERS.contains(&key) => format!("{key}=***"),
            _ => pair.to_owned(),
        })
        .collect();
    format!("{head}?{}{tail}", masked.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_parameters_and_known_secrets_never_reach_the_log() {
        let log = Log::default();
        log.hide("s3cr3t-value");
        log.add(
            true,
            "step",
            "auth.example.com/authorize?client_id=kern&code_challenge=abc&state=1",
        );
        log.add(
            true,
            "step",
            "POST /token · client_secret=s3cr3t-value · 200",
        );
        let events = log.events();
        assert_eq!(
            events[0].detail,
            "auth.example.com/authorize?client_id=kern&code_challenge=***&state=1"
        );
        assert!(!events[1].detail.contains("s3cr3t"), "{}", events[1].detail);
        assert_eq!(events[0].at.len(), 8);
        assert_eq!(
            mask_query("http://x/cb?code=9 tail"),
            "http://x/cb?code=*** tail"
        );
    }
}
