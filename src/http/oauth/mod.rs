//! OAuth 2.0 for `.http` files: `{{$auth.token("name")}}` in a request stands for the access
//! token of the entry `name` under `Security.Auth` in the environment files.
//!
//! [`config`] reads the entries, [`flow`] gets and refreshes tokens, [`store`] keeps them
//! and [`log`] tells what happened without telling a secret. Nothing here touches the
//! editor, so the module can move into a plugin.

pub mod config;
pub mod flow;
pub mod log;
pub mod store;

pub use config::{Config, Grant};
pub use flow::{Flow, Force, Token, unix_now};
pub use log::{Event, Log};
pub use store::{Keyring, Kept, Memory, Store};

use std::sync::Arc;

/// What a request, or a button, did with one entry: for the Authentication tab.
#[derive(Clone, Debug)]
pub struct Used {
    pub name: String,
    pub grant: Grant,
    pub scope: String,
    /// When the token stops working, if it says; `None` when there is no token.
    pub expires_at: Option<Option<u64>>,
    /// Where the token is kept.
    pub kept: Option<Kept>,
    /// What happened, step by step, without a secret.
    pub events: Vec<Event>,
    /// Why there is no token.
    pub error: Option<String>,
}

/// The tools of a flow that the application provides: where tokens are kept, how a browser
/// is opened, and what to tell a token apart by.
#[derive(Clone)]
pub struct Kit {
    pub store: Arc<dyn Store>,
    pub browser: Arc<dyn Fn(&str) + Send + Sync>,
    /// Tells the tokens of this project and environment from the others.
    pub scope: String,
    /// The longest a person is waited for.
    pub wait: std::time::Duration,
}

impl Kit {
    /// The key a token is kept under.
    pub fn key(&self, name: &str) -> String {
        format!("{}|{name}", self.scope)
    }

    /// Gets the token of `config` as `force` says, and reports what was done.
    pub fn token(&self, config: &Config, force: Force) -> (Result<Token, String>, Used) {
        let log = Log::default();
        let key = self.key(&config.name);
        let flow = Flow {
            log: &log,
            browser: &*self.browser,
            wait: self.wait,
            now: &unix_now,
            poll: None,
        };
        let result = flow::token(config, &key, &*self.store, &flow, force);
        let used = Used {
            name: config.name.clone(),
            grant: config.grant,
            scope: config.scope.clone(),
            expires_at: result.as_ref().ok().map(|token| token.expires_at),
            kept: self.store.kept(&key),
            events: log.events(),
            error: result.as_ref().err().cloned(),
        };
        (result, used)
    }

    /// What is known about the token of `name` without asking anyone.
    pub fn status(&self, name: &str) -> Option<Token> {
        self.store.load(&self.key(name))
    }

    /// Forgets the token of `name`.
    ///
    /// # Errors
    ///
    /// Fails when the store refuses.
    pub fn forget(&self, name: &str) -> Result<(), String> {
        self.store.delete(&self.key(name))
    }
}

#[cfg(test)]
mod tests;
