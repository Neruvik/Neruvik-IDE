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

#[cfg(test)]
mod tests;
