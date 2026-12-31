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

/// Worker-backed tests use explicit fixtures even if an old worker is beside the IDE.
fn has_elastic_fixtures(file: &std::path::Path, scenario: &scenario::Scenario) -> bool {
    if scenario.feature == "extensions.elasticsearch-marketplace" {
        return std::env::var_os("NERUVIK_QA_ELASTIC_CATALOG").is_some();
    }
    let elastic = file
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("elasticsearch-"));
    !elastic
        || std::env::var_os("NERUVIK_QA_ELASTIC_PLUGIN_DIR").is_some_and(|directory| {
            std::path::PathBuf::from(directory)
                .join("neruvik-elastic.json")
                .is_file()
        })
}
