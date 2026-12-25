//! Run targets that use the command line of Docker.
//!
//! [`container`] is the plugin `neruvik.docker`. The other modules are what every plugin that runs
//! programs with `docker` needs: [`client`] for the command itself and what it says about the
//! engine, [`process`] to find and end a program in a container, [`paths`] and [`variables`].
//!
//! Nothing here starts a program: the plugins answer with commands, which Neruvik runs on this
//! computer or in the place that the target runs through.

pub mod client;
pub mod container;
pub mod paths;
pub mod process;
pub mod variables;

use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
