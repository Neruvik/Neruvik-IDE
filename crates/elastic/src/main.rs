//! Persistent stdio worker for the Elasticsearch integration.
mod panel;
mod worker;

fn main() -> std::process::ExitCode {
    if worker::serve().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
