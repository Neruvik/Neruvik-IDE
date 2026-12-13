//! Where tokens are kept between requests and between sessions: the system's credential
//! store. Where there is none (a Linux desktop without a Secret Service) the token is kept
//! for the session only, and the log says so.

use super::flow::Token;
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// The service name in the system's credential store.
const SERVICE: &str = "neruvik-http";

/// Whether tokens stay in memory whatever the system offers. QA runs set this, so that a
/// scenario never writes to a person's Keychain.
static SESSION_ONLY: AtomicBool = AtomicBool::new(false);

/// Keeps tokens in memory only (`true`), or lets the credential store keep them (`false`).
pub fn session_only(on: bool) {
    SESSION_ONLY.store(on, Ordering::SeqCst);
}

fn in_memory() -> bool {
    SESSION_ONLY.load(Ordering::SeqCst)
}

/// Where a token was put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// In the system's credential store.
    Keyring,
    /// In memory, until the application closes.
    Session,
}

/// A place for tokens, by key.
pub trait Store: Send + Sync {
    fn load(&self, key: &str) -> Option<Token>;

    /// # Errors
    ///
    /// Fails when the token could not be kept even for the session.
    fn save(&self, key: &str, token: &Token) -> Result<Kept, String>;

    /// # Errors
    ///
    /// Fails when the store refuses to forget the token.
    fn delete(&self, key: &str) -> Result<(), String>;

    /// Where a token of `key` is kept now.
    fn kept(&self, key: &str) -> Option<Kept>;
}

/// Tokens in the credential store, with the session as the fallback.
#[derive(Default)]
pub struct Keyring {
    session: Mutex<BTreeMap<String, Token>>,
}

fn entry(key: &str) -> Result<keyring::Entry, String> {
    crate::credentials::entry(SERVICE, &format!("oauth:{key}"))
}

impl Store for Keyring {
    fn load(&self, key: &str) -> Option<Token> {
        let stored = entry(key)
            .ok()
            .filter(|_| !in_memory())
            .and_then(|entry| entry.get_password().ok())
            .and_then(|text| serde_json::from_str(&text).ok());
        stored.or_else(|| self.session.lock().ok()?.get(key).cloned())
    }

    fn save(&self, key: &str, token: &Token) -> Result<Kept, String> {
        let text = serde_json::to_string(token).map_err(|error| error.to_string())?;
        let saved = if in_memory() {
            Err(String::new())
        } else {
            entry(key).and_then(|entry| entry.set_password(&text).map_err(|e| e.to_string()))
        };
        let mut session = self.session.lock().map_err(|e| e.to_string())?;
        if saved.is_ok() {
            session.remove(key);
            Ok(Kept::Keyring)
        } else {
            session.insert(key.to_owned(), token.clone());
            Ok(Kept::Session)
        }
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        if let Ok(mut session) = self.session.lock() {
            session.remove(key);
        }
        if in_memory() {
            return Ok(());
        }
        match entry(key).map(|entry| entry.delete_credential()) {
            Ok(Ok(()) | Err(keyring::Error::NoEntry)) | Err(_) => Ok(()),
            Ok(Err(error)) => Err(error.to_string()),
        }
    }

    fn kept(&self, key: &str) -> Option<Kept> {
        if !in_memory() && entry(key).is_ok_and(|entry| entry.get_password().is_ok()) {
            Some(Kept::Keyring)
        } else if self.session.lock().ok()?.contains_key(key) {
            Some(Kept::Session)
        } else {
            None
        }
    }
}

/// Tokens in memory only. For tests.
#[cfg(test)]
#[derive(Default)]
pub struct Memory(Mutex<BTreeMap<String, Token>>);

#[cfg(test)]
impl Store for Memory {
    fn load(&self, key: &str) -> Option<Token> {
        self.0.lock().ok()?.get(key).cloned()
    }

    fn save(&self, key: &str, token: &Token) -> Result<Kept, String> {
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .insert(key.to_owned(), token.clone());
        Ok(Kept::Session)
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(key);
        Ok(())
    }

    fn kept(&self, key: &str) -> Option<Kept> {
        self.0
            .lock()
            .ok()?
            .contains_key(key)
            .then_some(Kept::Session)
    }
}
