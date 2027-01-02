//! Run targets on other computers, with the command `ssh` of OpenSSH.
//!
//! [`target`] is the plugin `neruvik.ssh`. The other modules know nothing of run targets as the
//! editor shows them: [`client`] makes the commands and reads what `ssh` knows about a host,
//! [`errors`] reads why it failed, [`hosts`] finds the names in the person's own settings,
//! [`hostkey`] is about the key of a host, [`askpass`] answers its questions, and [`quote`] and
//! [`remote`] write what a shell there reads.
//!
//! Nothing here starts a program: the plugin answers with commands, which Neruvik runs.

pub mod askpass;
pub mod client;
pub mod errors;
pub mod hostkey;
pub mod hosts;
pub mod remote;
pub mod target;

pub use neruvik_posix_target::quote;

use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
