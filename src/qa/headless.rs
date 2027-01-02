//! Runs scenarios inside `cargo test`: the real app, drawn frame by frame by `egui_kittest`
//! without a window, so widgets can be found and clicked by their accessible labels.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui::os::OperatingSystem;
use egui::{Modifiers, PointerButton};
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::{Harness, Node};

use super::runner::{self, Input, Report, Runner};
use super::scenario::{self, Mode, Scenario};
use crate::{App, preferences};

/// How many frames a widget has to stay where it is before a click. A scroll that was asked for
/// has started by then.
const STILL: u32 = 3;
/// The longest a scenario may run before it fails.
const SCENARIO_LIMIT: Duration = Duration::from_secs(120);

/// How long a click waits for its widget to appear, in seconds.
const CLICK_TIMEOUT: f64 = 3.0;

/// Run one scenario file, or return `None` when it does not run headless.
pub fn run(file: &Path) -> Result<Option<Report>, String> {
    let scenario = Scenario::load(file)?;
    #[cfg(feature = "marketplace")]
    let mut scenario = scenario;
    if !cfg!(feature = "http-scripts") && scenario.feature == "data.http-scripts" {
        return Ok(None);
    }
    if !cfg!(feature = "sqlite") && scenario.feature == "data.database" {
        return Ok(None);
    }
    let uses_marketplace = uses_marketplace(&scenario);
    if (uses_marketplace && !cfg!(feature = "marketplace"))
        || !super::has_elastic_fixtures(file, &scenario)
    {
        return Ok(None);
    }
    if !scenario.modes.contains(&Mode::Headless) {
        return Ok(None);
    }
    #[cfg(feature = "marketplace")]
    if let Some(kind) = marketplace_database(&scenario.feature)
        && !prepare_marketplace_database(&mut scenario, kind)?
    {
        return Ok(None);
    }
    let project = runner::prepare_project(file, &scenario)?;
    #[cfg(feature = "marketplace")]
    if marketplace_database(&scenario.feature) == Some(neruvik_database::Kind::Sqlite) {
        rusqlite::Connection::open(project.root.join(".neruvik/marketplace-qa.db"))
            .and_then(|db| db.execute_batch("CREATE TABLE marketplace_qa (id INTEGER)"))
            .map_err(|error| error.to_string())?;
    }
    #[cfg(feature = "marketplace")]
    let marketplace_profile = uses_marketplace
        .then(tempfile::tempdir)
        .transpose()
        .map_err(|error| error.to_string())?;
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
    let preferences = runner::preferences(&scenario)?;
    let installation = (scenario.feature == "extensions.native-manifest")
        .then(rejected_plugin_installation)
        .transpose()
        .map_err(|error| error.to_string())?;
    let trusted_root = installation.as_ref().map(tempfile::TempDir::path);
    let app = isolated_app(&ctx, &project.root, &scenario, preferences, trusted_root);
    #[cfg(feature = "marketplace")]
    let app = if let Some(profile) = marketplace_profile.as_ref() {
        with_marketplace(app, &ctx, profile.path(), file, &mut scenario)?
    } else {
        app
    };
    *harness.state_mut() = Some(app);

    let shown = file
        .strip_prefix(env!("CARGO_MANIFEST_DIR"))
        .unwrap_or(file);
    let runner = Runner::new(
        scenario,
        shown.to_path_buf(),
        Mode::Headless,
        os,
        project.root,
    );
    Ok(Some(run_frames(&mut harness, &ctx, runner)))
}

fn run_frames(
    harness: &mut Harness<'_, Option<App>>,
    ctx: &egui::Context,
    mut runner: Runner,
) -> Report {
    let start = Instant::now();
    // The label of the widget to click once it is on screen, and since when.
    let mut clicking: Option<(String, f64, PointerButton)> = None;
    let mut seen_at = None;
    while clicking.is_some() || !runner.done() {
        let now = start.elapsed().as_secs_f64();
        let Some(app) = harness.state_mut().as_mut() else {
            break;
        };
        if start.elapsed() > SCENARIO_LIMIT {
            runner.fail(
                format!("ran longer than {SCENARIO_LIMIT:?}"),
                Some(app),
                ctx,
            );
            break;
        }
        // Every frame says which modifiers are held, so a chord's are released after it.
        let mut modifiers = Modifiers::NONE;
        let mut typed = Vec::new();
        let input = if clicking.is_some() {
            Input::Nothing
        } else {
            runner.before_frame(app, ctx, now)
        };
        match input {
            Input::Nothing => {}
            Input::Events(events) => {
                modifiers = scenario::held(&events);
                typed = events;
            }
            Input::WindowFocus(focused) => harness.input_mut().focused = focused,
            Input::Click(label) => clicking = Some((label, now, PointerButton::Primary)),
            Input::ScrollTo(label) => {
                // The next step waits for the widget to be there and at rest.
                for node in named(harness, &label) {
                    node.scroll_to_me();
                }
            }
            Input::MiddleClick(label) => clicking = Some((label, now, PointerButton::Middle)),
            Input::RightClick(label) => clicking = Some((label, now, PointerButton::Secondary)),
            Input::Drop(paths) => {
                harness.input_mut().dropped_files = runner::dropped(paths);
            }
        }
        if let Some((label, since, button)) = &clicking {
            match click(harness, label, *button, &mut seen_at) {
                Ok(true) => (clicking, seen_at) = (None, None),
                Err(problem) if now - since >= CLICK_TIMEOUT => {
                    runner.fail_click(problem, harness.state().as_ref(), ctx);
                    break;
                }
                Ok(false) | Err(_) => {}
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
        if let Some(app) = harness.state().as_ref() {
            runner.after_frame(app, ctx, start.elapsed().as_secs_f64(), Some(&*harness));
        }
        // Saving, searching and reloading happen on worker threads: give them time.
        std::thread::sleep(Duration::from_millis(1));
    }
    runner.describe_screen(
        harness
            .query_all(By::new())
            .filter_map(|node| name(&node))
            .collect(),
    );
    if let Some(app) = harness.state_mut().as_mut() {
        app.shutdown();
    }
    runner.report()
}

/// What a person would call this widget: its label, the hint of an empty text field, or
/// the text it shows when it is only text or a list to choose from.
fn name(node: &Node<'_>) -> Option<String> {
    let node = node.accesskit_node();
    let text = match node.role() {
        Role::Label | Role::ComboBox => node.value(),
        _ => None,
    };
    text.or_else(|| node.label())
        .or_else(|| node.placeholder().map(str::to_owned))
}

/// Scenarios write paths with `/`; on Windows the app shows them with `\\`.
fn slashed(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    }
}

fn named<'h>(
    harness: &'h Harness<'_, Option<App>>,
    label: &'h str,
) -> impl Iterator<Item = Node<'h>> {
    harness.query_all(By::new()).filter(move |node| {
        let list = node.accesskit_node();
        // A list to choose from is found by what it shows and by the label of its field.
        let field = (list.role() == Role::ComboBox)
            .then(|| list.label())
            .flatten();
        [name(node), field]
            .iter()
            .flatten()
            .any(|name| slashed(name) == slashed(label))
    })
}

impl runner::Screen for Harness<'_, Option<App>> {
    fn visible(&self, label: &str) -> bool {
        named(self, label).next().is_some()
    }

    fn value(&self, label: &str) -> Option<String> {
        self.query_all(By::new()).find_map(|node| {
            let node = node.accesskit_node();
            if node.role() == Role::Label || node.label().as_deref() != Some(label) {
                return None;
            }
            if node.role() == Role::Switch {
                let on = egui::accesskit::Toggled::True;
                return node.toggled().map(|toggled| (toggled == on).to_string());
            }
            node.value()
        })
    }
}

/// Click the only widget with this label with `button`. A heading or a caption may share the text of the
/// button it belongs to, and a group of tabs the one of the panel it is in, so plain text and
/// groups give way to other widgets.
///
/// Scrolls the widget into view first, as a person does. Returns `false` while it still moves,
/// also when a list above it loads. `seen_at` keeps where it was, and for how many frames.
///
/// # Errors
///
/// Fails when there is no such widget, more than one, or it is disabled.
fn click(
    harness: &Harness<'_, Option<App>>,
    label: &str,
    button: PointerButton,
    seen_at: &mut Option<(egui::Rect, u32)>,
) -> Result<bool, String> {
    let mut nodes: Vec<_> = named(harness, label).collect();
    let control = |node: &Node<'_>| {
        !matches!(
            node.accesskit_node().role(),
            Role::Label
                | Role::TabList
                | Role::TabPanel
                | Role::RadioGroup
                | Role::Toolbar
                | Role::Pane
        )
    };
    if !nodes.iter().any(control) {
        // The name of a button or a tab can go on with a state, such as "Git, new changes".
        let more = format!("{label}, ");
        let states = harness.query_all(By::new()).filter(|node| {
            let role = node.accesskit_node().role();
            matches!(role, Role::Button | Role::Tab)
                && name(node).is_some_and(|name| name.starts_with(&more))
        });
        nodes.extend(states);
    }
    if nodes.len() > 1 {
        nodes.retain(control);
    }
    match nodes.as_slice() {
        [node] if node.accesskit_node().is_disabled() => Err(format!(
            "the widget labelled {label:?} to click is disabled"
        )),
        [node] => {
            let frames = match *seen_at {
                Some((rect, frames)) if rect == node.rect() => frames + 1,
                _ => 0,
            };
            *seen_at = Some((node.rect(), frames));
            if frames == 0 {
                node.scroll_to_me();
            }
            let still = frames == STILL;
            if still {
                node.click_button(button);
            }
            Ok(still)
        }
        found => Err(format!(
            "{} widgets labelled {label:?} to click",
            found.len()
        )),
    }
}

/// The platform whose shortcuts to simulate: `NERUVIK_QA_OS` (`mac`, `windows` or
/// `linux`) when set, the host's otherwise. Code that checks the platform at compile time
/// still follows the host.
fn uses_marketplace(scenario: &Scenario) -> bool {
    matches!(
        scenario.feature.as_str(),
        "extensions.marketplace"
            | "extensions.native-registration"
            | "extensions.run-targets"
            | "extensions.sdk-counter"
            | "extensions.elasticsearch-marketplace"
    ) || marketplace_database(&scenario.feature).is_some()
}

fn simulated_os() -> OperatingSystem {
    match std::env::var("NERUVIK_QA_OS").as_deref() {
        Ok("mac") => OperatingSystem::Mac,
        Ok("windows") => OperatingSystem::Windows,
        Ok("linux") => OperatingSystem::Nix,
        _ => OperatingSystem::from_target_os(),
    }
}

/// The app with the scenario's preferences instead of the person's, no recent projects,
/// only the scenario's language servers, and the project open.
fn isolated_app(
    ctx: &egui::Context,
    root: &Path,
    scenario: &Scenario,
    preferences: preferences::Preferences,
    trusted_root: Option<&Path>,
) -> App {
    let mut app = App::new(ctx, None);
    app.recent_path = None;
    app.preferences_path = None;
    app.panels = crate::tool_windows::ToolWindows::restored(&preferences.tool_windows);
    app.preferences = preferences;
    let elastic_root = trusted_root.map(Path::to_owned).or_else(|| {
        (scenario.feature != "extensions.elasticsearch-marketplace")
            .then(|| std::env::var_os("NERUVIK_QA_ELASTIC_PLUGIN_DIR").map(PathBuf::from))
            .flatten()
    });
    if let Some(directory) = elastic_root {
        app.elastic_fixture = true;
        app.elastic_host = neruvik_plugin_host::Host::installed_at(directory);
    }
    if app.elastic_fixture {
        app.elastic_host
            .set_enabled(app.preferences.elasticsearch_enabled);
    }
    if let Some(directory) = std::env::var_os("NERUVIK_QA_WATCH_PLUGIN_DIR") {
        app.watch_host = crate::watch::host_at(directory.into());
    }
    app.language_servers = !scenario.language_servers.is_empty();
    // A deleted file goes to a folder of the project, not into the person's own trash.
    app.tree_state.disposal =
        crate::tree_ops::Disposal::Folder(root.join(".neruvik").join("trash"));
    // The person's own credential store is never touched.
    app.target_storage =
        crate::run_targets::Storage::in_memory(root.join(".neruvik").join("qa-run-targets.json"));
    if !scenario.computer.is_empty() {
        know_targets(&app.target_storage, root, &scenario.computer);
    }
    app.open_project(root, ctx);
    app
}

/// Keeps the values that the scenario's person entered for run targets before.
fn know_targets(
    storage: &crate::run_targets::Storage,
    root: &Path,
    known: &BTreeMap<String, BTreeMap<String, String>>,
) {
    let settings = crate::workspace::read_json(&root.join(".neruvik/config.json"));
    let settings: crate::Settings = settings.expect("the project's settings");
    let mut targets = storage.load(root, &settings.run_targets);
    for (id, values) in known {
        let target = targets.iter_mut().find(|target| target.saved.id == *id);
        let target = target.expect("a target with this ID");
        target.local.values.clone_from(values);
    }
    storage
        .save(root, &[], &targets)
        .expect("a file to keep them");
}

fn rejected_plugin_installation() -> std::io::Result<tempfile::TempDir> {
    use neruvik_plugin_api::{Identity, Manifest, Permission};
    let directory = tempfile::tempdir()?;
    let identity = Identity::elastic();
    let manifest = Manifest {
        id: identity.id,
        name: "Elasticsearch".into(),
        version: "1.0.0".into(),
        protocol_version: identity.protocol_version,
        capabilities: identity.capabilities,
        executable: format!("neruvik-elastic{}", std::env::consts::EXE_SUFFIX),
        permissions: vec![Permission::WorkspaceWrite],
        dependencies: vec![],
    };
    std::fs::write(directory.path().join(&manifest.executable), [])?;
    std::fs::write(
        directory.path().join("neruvik-elastic.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    Ok(directory)
}

fn marketplace_database(feature: &str) -> Option<neruvik_database::Kind> {
    use neruvik_database::Kind;
    match feature {
        "extensions.marketplace-sqlite" => Some(Kind::Sqlite),
        "extensions.marketplace-postgres" => Some(Kind::Postgres),
        "extensions.marketplace-mysql" | "data.table-page-mysql" => Some(Kind::Mysql),
        _ => None,
    }
}

#[cfg(feature = "marketplace")]
fn prepare_marketplace_database(
    scenario: &mut Scenario,
    kind: neruvik_database::Kind,
) -> Result<bool, String> {
    use neruvik_database::Kind;
    let port_variable = match kind {
        Kind::Sqlite => None,
        Kind::Postgres => Some("NERUVIK_QA_MARKETPLACE_POSTGRES_PORT"),
        Kind::Mysql => Some("NERUVIK_QA_MARKETPLACE_MYSQL_PORT"),
    };
    let settings = std::path::PathBuf::from(".neruvik/config.json");
    if let Some(variable) = port_variable {
        let Some(port) = std::env::var_os(variable) else {
            return Ok(false);
        };
        let port = port
            .to_str()
            .and_then(|port| port.parse::<std::num::NonZeroU16>().ok())
            .ok_or_else(|| format!("{variable} must be a local TCP port"))?;
        let config = scenario
            .files
            .get_mut(&settings)
            .ok_or("Missing saved data source in the Marketplace database scenario")?;
        *config = config.replace("${DB_PORT}", &port.to_string());
    }
    let config = scenario
        .files
        .get(&settings)
        .ok_or("Missing saved data source in the Marketplace database scenario")?;
    scenario
        .steps
        .push(scenario::Step::Expect(Box::new(scenario::Expect {
            files: [(settings, config.clone())].into(),
            ..scenario::Expect::default()
        })));
    Ok(true)
}

#[cfg(feature = "marketplace")]
fn with_marketplace(
    mut app: App,
    ctx: &egui::Context,
    profile: &Path,
    file: &Path,
    scenario: &mut Scenario,
) -> Result<App, String> {
    match scenario.feature.as_str() {
        "extensions.native-registration" => {
            let binary = super::fakes::compiled(file)?;
            crate::marketplace::tests::seed_sdk_ui(profile, &binary)?;
        }
        "extensions.run-targets" => {
            crate::marketplace::tests::seed_run_targets_ui(profile)?;
            // Here the example comes from the catalog alone.
            app.target_plugins = crate::run_targets::plugins::Registry::empty();
        }
        "extensions.elasticsearch-marketplace" => {
            let directory = PathBuf::from(
                std::env::var_os("NERUVIK_QA_ELASTIC_CATALOG")
                    .ok_or("Missing Elasticsearch catalog")?,
            );
            let public_key = std::fs::read_to_string(directory.join("public-key.txt"))
                .map_err(|error| error.to_string())?;
            for step in &mut scenario.steps {
                if let scenario::Step::Paste(text) = step {
                    match text.as_str() {
                        "${ELASTIC_CATALOG}" => *text = directory.display().to_string(),
                        "${ELASTIC_PUBLIC_KEY}" => *text = public_key.trim().to_owned(),
                        _ => {}
                    }
                }
            }
        }
        "extensions.sdk-counter" => {
            let (catalog, key) = crate::marketplace::tests::counter_catalog(profile)?;
            for step in &mut scenario.steps {
                if let scenario::Step::Paste(text) = step {
                    match text.as_str() {
                        "${COUNTER_CATALOG}" => *text = catalog.display().to_string(),
                        "${COUNTER_PUBLIC_KEY}" => text.clone_from(&key),
                        _ => {}
                    }
                }
            }
        }
        feature => {
            if let Some(kind) = marketplace_database(feature) {
                crate::marketplace::tests::seed_database_ui(profile, kind)?;
            } else {
                crate::marketplace::tests::seed_ui(profile)?;
            }
        }
    }
    app.marketplace =
        crate::marketplace::Marketplace::new(Some(&profile.join("preferences.json")), ctx);
    Ok(app)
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
