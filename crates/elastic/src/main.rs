//! Persistent stdio worker for the Elasticsearch integration.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;

mod panel;
mod worker;

fn main() -> std::process::ExitCode {
    if worker::serve().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
