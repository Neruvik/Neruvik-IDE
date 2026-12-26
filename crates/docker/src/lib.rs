//! Run targets that use the command line of Docker.
//!
//! [`container`] is the plugin `neruvik.docker` and [`compose`] the plugin `neruvik.docker-compose`.
//! The other modules are what both need: [`client`] for the command itself and what it says about
//! the engine, [`common`] for what a program in a container has, [`process`] to find and end it,
//! [`paths`] and [`variables`].
//!
//! Nothing here starts a program: the plugins answer with commands, which Neruvik runs on this
//! computer or in the place that the target runs through.

pub mod client;
pub mod common;
pub mod compose;
pub mod container;
pub mod paths;
pub mod process;
pub mod variables;

use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
