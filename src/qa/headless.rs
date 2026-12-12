//! Runs scenarios inside `cargo test`: the real app, drawn frame by frame by `egui_kittest`
//! without a window, so widgets can be found and clicked by their accessible labels.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Modifiers;
use egui::os::OperatingSystem;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::runner::{self, Input, Report, Runner};
use super::scenario::{self, Mode, Scenario};
use crate::{App, preferences};

/// The longest a scenario may run before it fails.
const SCENARIO_LIMIT: Duration = Duration::from_secs(120);

/// Run one scenario file, or return `None` when it does not run headless.
pub fn run(file: &Path) -> Result<Option<Report>, String> {
    let scenario = Scenario::load(file)?;
    if !scenario.modes.contains(&Mode::Headless) {
        return Ok(None);
    }
    let (_project, root) = runner::prepare_project(file, &scenario)?;
    let os = scenario.os.map_or_else(simulated_os, Into::into);

    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui_state(
            |ui, app: &mut Option<App>| {
                if let Some(app) = app {
                    app.background(&ui.ctx().clone());
                    app.draw(ui);
                }
            },
            None,
        );
    let ctx = harness.ctx.clone();
    ctx.set_os(os);
    // The harness panics on a missing glyph. The bundled fonts lack some symbols that the
    // system's fonts have in a real window, so draw a box as the app does.
    ctx.set_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Tofu);
    *harness.state_mut() = Some(isolated_app(&ctx, &root));

    let shown = file
        .strip_prefix(env!("CARGO_MANIFEST_DIR"))
        .unwrap_or(file);
    let mut runner = Runner::new(scenario, shown.to_path_buf(), Mode::Headless, os, root);
    let start = Instant::now();
    while !runner.done() {
        let now = start.elapsed().as_secs_f64();
        let Some(app) = harness.state_mut().as_mut() else {
            break;
        };
        if start.elapsed() > SCENARIO_LIMIT {
            runner.fail(format!("ran longer than {SCENARIO_LIMIT:?}"), Some(app));
            break;
        }
        // Every frame says which modifiers are held, so a chord's are released after it.
        let mut modifiers = Modifiers::NONE;
        let mut typed = Vec::new();
        match runner.before_frame(app, now) {
            Input::Nothing => {}
            Input::Events(events) => {
                modifiers = scenario::held(&events);
                typed = events;
            }
            Input::WindowFocus(focused) => harness.input_mut().focused = focused,
            Input::Click(label) => {
                let Some(node) = harness.query_by_label(&label) else {
                    let problem = format!("no widget labelled {label:?} to click");
                    runner.fail(problem, harness.state().as_ref());
                    break;
                };
                node.click();
            }
        }
        let input = &mut harness.input_mut().events;
        input.push(egui::Event::ModifiersChanged(modifiers));
        input.extend(typed);
        harness.input_mut().time = Some(now);
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                runner.set_clipboard(text.clone());
            }
        }
        let visible = |label: &str| harness.query_by_label(label).is_some();
        if let Some(app) = harness.state().as_ref() {
            runner.after_frame(app, start.elapsed().as_secs_f64(), Some(&visible));
        }
        // Saving, searching and reloading happen on worker threads: give them time.
        std::thread::sleep(Duration::from_millis(1));
    }
    if let Some(app) = harness.state_mut().as_mut() {
        app.shutdown();
    }
    Ok(Some(runner.report()))
}

/// The platform whose shortcuts to simulate: `NERUVIK_QA_OS` (`mac`, `windows` or
/// `linux`) when set, the host's otherwise. Code that checks the platform at compile time
/// still follows the host.
fn simulated_os() -> OperatingSystem {
    match std::env::var("NERUVIK_QA_OS").as_deref() {
        Ok("mac") => OperatingSystem::Mac,
        Ok("windows") => OperatingSystem::Windows,
        Ok("linux") => OperatingSystem::Nix,
        _ => OperatingSystem::from_target_os(),
    }
}

/// The app with the defaults instead of the person's preferences, no recent projects,
/// no language servers, and the project open.
fn isolated_app(ctx: &egui::Context, root: &Path) -> App {
    let mut app = App::new(ctx, None);
    app.recent_path = None;
    app.preferences_path = None;
    app.preferences = preferences::Preferences::default();
    app.language_servers = false;
    app.open_project(root, ctx);
    app
}

/// The scenario folder of the repository.
pub fn scenarios_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("qa")
        .join("scenarios")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every scenario in `qa/scenarios` that runs headless. Set `NERUVIK_QA_FILTER` to a
    /// part of a file path to run only the matching ones, and `NERUVIK_QA_REPORT` to a
    /// file to write the JSON report to.
    #[test]
    fn qa_scenarios_pass() {
        let filter = std::env::var("NERUVIK_QA_FILTER").unwrap_or_default();
        let files = runner::scenario_files(&scenarios_dir()).unwrap();
        assert!(!files.is_empty(), "no scenarios under qa/scenarios");
        let mut failures = Vec::new();
        let mut reports = Vec::new();
        let mut errors = Vec::new();
        let mut ran = 0;
        for file in files
            .iter()
            .filter(|file| file.to_string_lossy().contains(&filter))
        {
            match run(file) {
                Ok(Some(report)) => {
                    ran += 1;
                    if let Err(problem) = runner::verdict(&report, report.known_issue.as_deref()) {
                        failures.push(problem);
                    }
                    reports.push(report);
                }
                Ok(None) => {}
                Err(error) => {
                    failures.push(error.clone());
                    errors.push(error);
                }
            }
        }
        if let Ok(path) = std::env::var("NERUVIK_QA_REPORT") {
            let summary = serde_json::json!({
                "mode": Mode::Headless,
                "os": format!("{:?}", simulated_os()),
                "passed": failures.is_empty(),
                "errors": errors,
                "scenarios": reports,
            });
            std::fs::write(&path, serde_json::to_string_pretty(&summary).unwrap()).unwrap();
        }
        assert!(
            failures.is_empty(),
            "{} of {ran} scenarios failed:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}
