//! QA scenarios: JSON files under `qa/scenarios` that open a fixture project, act as a
//! person would and check what the app shows. `cargo test` runs them headless; the real
//! binary runs them in a window with `--qa-script`. See `docs/qa/README.md`.
mod fakes;
#[cfg(test)]
mod headless;
pub mod live;
mod probe;
mod runner;
mod scenario;
