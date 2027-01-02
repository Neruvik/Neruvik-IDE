//! Run targets in the distributions of the Windows Subsystem for Linux, with `wsl.exe`.
//!
//! [`target`] is the plugin `neruvik.wsl`. The other modules know nothing of run targets as the
//! editor shows them, so that other parts of Neruvik that work in a distribution can use them:
//! [`distributions`] lists the distributions and reads why `wsl.exe` failed, [`paths`] says where
//! a path of Windows is in a distribution, and [`launch`] writes what runs there.
//!
//! Nothing here starts a program: the plugin answers with commands, which Neruvik runs.

pub mod distributions;
pub mod launch;
pub mod paths;
pub mod target;

use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
