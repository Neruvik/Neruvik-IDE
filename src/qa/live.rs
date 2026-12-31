//! `neruvik --qa-script <file or folder>... [--qa-report <file>]`: runs scenarios in the
//! real binary and a real window, so the native clipboard, windowing and file system take
//! part. Input goes in through eframe's raw input hook, as if typed. The process exits
//! with 0 when every scenario passed and 1 otherwise; the report is JSON.
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{Context, Event, Modifiers, RawInput};

use super::runner::{self, Input, Report, Runner};
use super::scenario::{self, Mode, Scenario};
use crate::{App, i18n, theme, workspace};

/// The longest a scenario may run before it fails.
const SCENARIO_LIMIT: Duration = Duration::from_secs(120);

pub struct Options {
    scripts: Vec<PathBuf>,
    report: Option<PathBuf>,
}

/// The QA options when the command line asks for a QA run.
pub fn scripts_from_args(args: impl Iterator<Item = OsString>) -> Option<Options> {
    let mut args = args.skip(1).peekable();
    if args.peek().is_none_or(|first| first != "--qa-script") {
        return None;
    }
    args.next();
    let mut options = Options {
        scripts: Vec::new(),
        report: None,
    };
    while let Some(arg) = args.next() {
        if arg == "--qa-report" {
            options.report = args.next().map(PathBuf::from);
        } else {
            options.scripts.push(PathBuf::from(arg));
        }
    }
    Some(options)
}

/// The size of the window: 1400 × 900 unless `NERUVIK_QA_WINDOW` says `WIDTHxHEIGHT`, which a
/// person who wants to look at the window uses to get the size of a design.
fn window_size() -> [f32; 2] {
    std::env::var("NERUVIK_QA_WINDOW")
        .ok()
        .and_then(|text| {
            let (width, height) = text.split_once('x')?;
            Some([width.trim().parse().ok()?, height.trim().parse().ok()?])
        })
        .unwrap_or([1400.0, 900.0])
}

/// Run the scenarios, write the report and exit.
pub fn run(options: Options) -> eframe::Result {
    // Before any thread starts: keep the person's preferences and recent projects apart.
    let config = tempfile::tempdir().ok();
    if let Some(config) = &config {
        // SAFETY: `main` calls `run` first, before anything starts a thread, so no other
        // thread reads or writes the environment.
        unsafe { std::env::set_var(workspace::CONFIG_DIR_VAR, config.path()) };
    }
    i18n::apply(i18n::Language::English);
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for script in &options.scripts {
        if script.is_dir() {
            match runner::scenario_files(script) {
                Ok(found) => files.extend(found),
                Err(error) => errors.push(format!("{}: {error}", script.display())),
            }
        } else {
            files.push(script.clone());
        }
    }
    if files.is_empty() {
        errors.push("no scenario files to run".to_owned());
    }
    let report = options.report;
    let result = eframe::run_native(
        "Neruvik QA",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size(window_size())
                .with_app_id("neruvik-ide-qa"),
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::chrome::install_native_fonts(&cc.egui_ctx);
            Ok(Box::new(Live::new(files, errors, report)))
        }),
    );
    let passed = LIVE_PASSED.load(std::sync::atomic::Ordering::SeqCst);
    // `exit` skips destructors: remove the temporary settings folder first.
    drop(config);
    result?;
    std::process::exit(i32::from(!passed));
}

/// Whether every scenario passed, read once the window has closed.
static LIVE_PASSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Live {
    files: Vec<PathBuf>,
    reports: Vec<Report>,
    /// Problems with files that could not run at all.
    errors: Vec<String>,
    report: Option<PathBuf>,
    current: Option<Current>,
    /// Input for the next frame.
    pending: Vec<Event>,
    /// Files to drop in the next frame.
    dropped: Vec<PathBuf>,
    /// Whether the app is told that the window has focus. The system does not decide: under
    /// a bare X server no window ever has it.
    focused: bool,
    modifiers: Modifiers,
    clipboard: Option<arboard::Clipboard>,
    finished: bool,
}

struct Current {
    app: App,
    runner: Runner,
    started: Instant,
    _project: runner::Project,
}

impl Live {
    fn new(mut files: Vec<PathBuf>, errors: Vec<String>, report: Option<PathBuf>) -> Self {
        files.reverse();
        Self {
            files,
            reports: Vec::new(),
            errors,
            report,
            current: None,
            pending: Vec::new(),
            dropped: Vec::new(),
            focused: true,
            modifiers: Modifiers::NONE,
            clipboard: arboard::Clipboard::new().ok(),
            finished: false,
        }
    }

    /// Start the next scenario that runs live, or `None` when none are left.
    fn start_next(&mut self, ctx: &Context) -> Option<Current> {
        while let Some(file) = self.files.pop() {
            match start(&file, ctx) {
                Ok(Some(current)) => return Some(current),
                Ok(None) => {}
                Err(error) => self.errors.push(error),
            }
        }
        None
    }

    fn finish(&mut self, ctx: &Context) {
        self.finished = true;
        let problems: Vec<String> = self
            .reports
            .iter()
            .filter_map(|report| runner::verdict(report, report.known_issue.as_deref()).err())
            .collect();
        let passed = self.errors.is_empty() && problems.is_empty();
        LIVE_PASSED.store(passed, std::sync::atomic::Ordering::SeqCst);
        let summary = serde_json::json!({
            "mode": Mode::Live,
            "passed": passed,
            "errors": self.errors,
            "problems": problems,
            "scenarios": self.reports,
        });
        let text = serde_json::to_string_pretty(&summary).unwrap_or_default();
        match &self.report {
            Some(path) => {
                if let Err(error) = fs::write(path, &text) {
                    eprintln!("neruvik: writing {}: {error}", path.display());
                }
            }
            None => println!("{text}"),
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

fn start(file: &Path, ctx: &Context) -> Result<Option<Current>, String> {
    let scenario = Scenario::load(file)?;
    // A live run has the host's own shortcuts; scenarios for another platform skip.
    let other_os = scenario
        .os
        .is_some_and(|os| egui::os::OperatingSystem::from(os) != ctx.os());
    if !scenario.modes.contains(&Mode::Live)
        || other_os
        || !super::has_elastic_fixtures(file, &scenario)
    {
        return Ok(None);
    }
    let preferences = runner::preferences(&scenario)?;
    let project = runner::prepare_project(file, &scenario)?;
    // Each scenario starts as a fresh session: no focus, window positions or widget state
    // left over from the one before.
    ctx.memory_mut(|memory| *memory = egui::Memory::default());
    let mut app = App::new(ctx, None);
    app.preferences = preferences;
    if let Some(directory) = std::env::var_os("NERUVIK_QA_ELASTIC_PLUGIN_DIR") {
        app.elastic_fixture = true;
        app.elastic_host = neruvik_plugin_host::Host::installed_at(directory.into());
        app.elastic_host
            .set_enabled(app.preferences.elasticsearch_enabled);
    }
    app.language_servers = !scenario.language_servers.is_empty();
    theme::apply(ctx, &app.preferences.theme);
    // A deleted file goes to a folder of the project, not into the person's own trash.
    app.tree_state.disposal =
        crate::tree_ops::Disposal::Folder(project.root.join(".neruvik").join("trash"));
    app.open_project(&project.root, ctx);
    let runner = Runner::new(
        scenario,
        file.to_path_buf(),
        Mode::Live,
        ctx.os(),
        project.root.clone(),
    );
    Ok(Some(Current {
        app,
        runner,
        started: Instant::now(),
        _project: project,
    }))
}

impl eframe::App for Live {
    fn raw_input_hook(&mut self, _ctx: &Context, raw_input: &mut RawInput) {
        raw_input.focused = self.focused;
        if !self.dropped.is_empty() {
            raw_input.dropped_files = runner::dropped(std::mem::take(&mut self.dropped));
        }
        if !self.pending.is_empty() {
            raw_input
                .events
                .push(Event::ModifiersChanged(self.modifiers));
            raw_input.events.append(&mut self.pending);
        } else if self.modifiers != Modifiers::NONE {
            // The frame after a chord: release the modifiers it held.
            self.modifiers = Modifiers::NONE;
            raw_input
                .events
                .push(Event::ModifiersChanged(Modifiers::NONE));
        }
    }

    fn ui(&mut self, root: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        if self.finished {
            return;
        }
        if self.current.is_none() {
            self.current = self.start_next(ctx);
            if self.current.is_none() {
                self.finish(ctx);
                return;
            }
        }
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.app.background(ctx);
        current.app.draw(root);
        let now = current.started.elapsed().as_secs_f64();
        current.runner.after_frame(&current.app, ctx, now, None);
        if current.started.elapsed() > SCENARIO_LIMIT {
            let problem = format!("ran longer than {SCENARIO_LIMIT:?}");
            current.runner.fail(problem, Some(&current.app), ctx);
        }
        if current.runner.done() {
            self.reports.push(current.runner.report());
            current.app.shutdown();
            self.current = None;
            self.focused = true;
            ctx.request_repaint();
            return;
        }
        if let Some(text) = self
            .clipboard
            .as_mut()
            .and_then(|board| board.get_text().ok())
        {
            current.runner.set_clipboard(text);
        }
        match current.runner.before_frame(&mut current.app, ctx, now) {
            Input::Nothing => {}
            Input::Events(events) => {
                self.modifiers = scenario::held(&events);
                self.pending = events;
            }
            Input::WindowFocus(focused) => self.focused = focused,
            Input::Drop(paths) => self.dropped = paths,
            Input::Click(_) | Input::ScrollTo(_) | Input::MiddleClick(_) | Input::RightClick(_) => {
                let problem = "`click`, `middle_click` and `right_click` run only headless".into();
                current.runner.fail(problem, Some(&current.app), ctx);
            }
        }
        ctx.request_repaint();
    }

    fn on_exit(&mut self, #[cfg(feature = "minimal")] _gl: Option<&eframe::glow::Context>) {
        if let Some(current) = self.current.as_mut() {
            current.app.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qa_arguments_need_the_flag_first() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(scripts_from_args(args(&["neruvik", "project"]).into_iter()).is_none());
        let options = scripts_from_args(
            args(&[
                "neruvik",
                "--qa-script",
                "a.json",
                "dir",
                "--qa-report",
                "out.json",
            ])
            .into_iter(),
        )
        .unwrap();
        assert_eq!(
            options.scripts,
            [PathBuf::from("a.json"), PathBuf::from("dir")]
        );
        assert_eq!(options.report, Some(PathBuf::from("out.json")));
    }
}
