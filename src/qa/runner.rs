//! Steps through a scenario one frame at a time. The same runner serves the headless
//! driver in `cargo test` and the live driver in the real window: before a frame it says
//! what input to send, after it checks what the app shows.
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::os::OperatingSystem;
use egui::{Context, Event, Modifiers, PointerButton};
use serde::Serialize;

use super::fakes::{self, Fakes};
use super::probe::{self, State};
use super::scenario::{self, Mode, Scenario, Step};
use crate::App;
use crate::preferences::Preferences;
use crate::ui::editor::Layout;

/// What the driver sends in the next frame.
#[derive(Debug, PartialEq)]
pub enum Input {
    Nothing,
    Events(Vec<Event>),
    /// Click the widget with this accessible label.
    Click(String),
    /// Scroll to the widget with this accessible label.
    ScrollTo(String),
    /// Click the widget with this accessible label with the middle button.
    MiddleClick(String),
    /// Click the widget with this accessible label with the right button.
    RightClick(String),
    /// Files dropped on the window.
    Drop(Vec<PathBuf>),
    /// The window gains or loses the system's focus, until told otherwise.
    WindowFocus(bool),
}

/// How a run ended.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub scenario: String,
    /// The known bug the scenario reproduces, when it carries one.
    pub known_issue: Option<String>,
    pub feature: String,
    pub file: PathBuf,
    pub mode: Mode,
    pub passed: bool,
    /// Steps completed.
    pub steps: usize,
    pub failure: Option<Failure>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    /// The 1-based step that failed.
    pub step: usize,
    pub problems: Vec<String>,
    pub state: Option<State>,
    /// The accessible labels on screen, when the driver can tell.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// The widgets of a frame, by their accessible names.
pub trait Screen {
    fn visible(&self, label: &str) -> bool;
    /// What a field, a list, a switch or a group of options has as its value.
    fn value(&self, label: &str) -> Option<String>;
}

pub struct Runner {
    scenario: Scenario,
    file: PathBuf,
    mode: Mode,
    os: OperatingSystem,
    root: PathBuf,
    next: usize,
    /// Frames to let pass before the next step, so the app reacts to the last input.
    settle: u32,
    /// Input for the coming frames, one entry each, such as the parts of a drag.
    queued: VecDeque<Vec<Event>>,
    /// When the current `expect` step started waiting.
    waiting_since: Option<f64>,
    /// What a paste inserts: the text last copied or pasted.
    clipboard: String,
    failure: Option<Failure>,
}

impl Runner {
    pub fn new(
        scenario: Scenario,
        file: PathBuf,
        mode: Mode,
        os: OperatingSystem,
        root: PathBuf,
    ) -> Self {
        Self {
            scenario,
            file,
            mode,
            os,
            root,
            next: 0,
            settle: 0,
            queued: VecDeque::new(),
            waiting_since: None,
            clipboard: String::new(),
            failure: None,
        }
    }

    pub fn done(&self) -> bool {
        self.failure.is_some()
            || (self.next >= self.scenario.steps.len()
                && self.settle == 0
                && self.queued.is_empty())
    }

    pub fn report(&self) -> Report {
        Report {
            scenario: self.scenario.name.clone(),
            known_issue: self.scenario.known_issue.clone(),
            feature: self.scenario.feature.clone(),
            file: self.file.clone(),
            mode: self.mode,
            passed: self.failure.is_none() && self.done(),
            steps: self.next,
            failure: self.failure.clone(),
        }
    }

    /// Record text the app copied, or that is on the real clipboard.
    pub fn set_clipboard(&mut self, text: String) {
        self.clipboard = text;
    }

    /// Fail the run from outside, such as when a step needs something the driver lacks.
    pub fn fail(&mut self, problem: String, app: Option<&App>, ctx: &Context) {
        if self.failure.is_none() {
            self.failure = Some(Failure {
                step: self.next + 1,
                problems: vec![problem],
                state: app.map(|app| State::of(app, ctx)),
                labels: Vec::new(),
            });
        }
    }

    /// Add what was on screen to a failure, for the person who reads the report.
    #[cfg(test)]
    pub fn describe_screen(&mut self, labels: Vec<String>) {
        if let Some(failure) = &mut self.failure {
            failure.labels = labels;
        }
    }

    /// The widget of the click last asked for did not appear in time.
    #[cfg(test)]
    pub fn fail_click(&mut self, problem: String, app: Option<&App>, ctx: &Context) {
        // `before_frame` already moved past the click.
        self.next -= 1;
        self.fail(problem, app, ctx);
    }

    /// Carry out the next step that needs no frame of its own and say what input the
    /// coming frame should carry.
    pub fn before_frame(&mut self, app: &mut App, ctx: &Context, now: f64) -> Input {
        if self.done() {
            return Input::Nothing;
        }
        if let Some(events) = self.queued.pop_front() {
            return Input::Events(events);
        }
        if self.settle > 0 {
            self.settle -= 1;
            return Input::Nothing;
        }
        let Some(step) = self.scenario.steps.get(self.next) else {
            return Input::Nothing;
        };
        if matches!(step, Step::Expect(_)) {
            self.waiting_since.get_or_insert(now);
            return Input::Nothing;
        }
        match self.carry_out(app, ctx) {
            Ok(input) => {
                self.next += 1;
                // One frame for the input, one for what it set off, such as a queued jump.
                self.settle = self.settle.max(1);
                input
            }
            Err(problem) => {
                self.fail(problem, Some(app), ctx);
                Input::Nothing
            }
        }
    }

    /// Carry out the next step, which is not an `expect`.
    fn carry_out(&mut self, app: &mut App, ctx: &Context) -> Result<Input, String> {
        let Some(step) = self.scenario.steps.get(self.next) else {
            return Ok(Input::Nothing);
        };
        Ok(match step {
            Step::Expect(_) => Input::Nothing,
            Step::Frames(frames) => {
                self.settle = *frames;
                Input::Nothing
            }
            Step::Open(path) => {
                app.open_tab(&probe::native(path));
                Input::Nothing
            }
            Step::Diff(path) => {
                app.show_changes_diff(&probe::native(path), ctx);
                Input::Nothing
            }
            Step::Compare(path) => {
                app.open_compare(&probe::native(path), crate::compare::Version::Head);
                Input::Nothing
            }
            Step::Commit(revision) => {
                app.show_commit(revision, ctx);
                Input::Nothing
            }
            Step::Keys(keys) => Input::Events(
                scenario::chords(keys, self.os)?
                    .iter()
                    .flat_map(|chord| chord.events(&self.clipboard))
                    .collect(),
            ),
            Step::Type(text) => Input::Events(scenario::typed(text)),
            Step::WindowFocus(focused) => Input::WindowFocus(*focused),
            Step::Paste(text) => {
                self.clipboard.clone_from(text);
                Input::Events(vec![Event::Paste(text.clone())])
            }
            Step::Click(label) if self.mode == Mode::Headless => Input::Click(label.clone()),
            Step::Click(_) => return Err("`click` runs only headless".into()),
            Step::ScrollTo(label) if self.mode == Mode::Headless => Input::ScrollTo(label.clone()),
            Step::ScrollTo(_) => return Err("`scroll_to` runs only headless".into()),
            Step::MiddleClick(label) if self.mode == Mode::Headless => {
                Input::MiddleClick(label.clone())
            }
            Step::MiddleClick(_) => return Err("`middle_click` runs only headless".into()),
            Step::RightClick(label) if self.mode == Mode::Headless => {
                Input::RightClick(label.clone())
            }
            Step::RightClick(_) => return Err("`right_click` runs only headless".into()),
            Step::ClickText(click) => {
                let held = scenario::modifiers(&click.modifiers, self.os)?;
                let at = text_position(ctx, click.at)?;
                self.queued.push_back(vec![Event::PointerMoved(at)]);
                for _ in 0..click.clicks {
                    self.queued.push_back(button(at, true, held));
                    self.queued.push_back(button(at, false, held));
                }
                Input::Nothing
            }
            Step::DragText(drag) => {
                let held = scenario::modifiers(&drag.modifiers, self.os)?;
                let from = text_position(ctx, drag.from)?;
                let to = text_position(ctx, drag.to)?;
                let moved = |at| vec![Event::ModifiersChanged(held), Event::PointerMoved(at)];
                self.queued.extend([
                    vec![Event::PointerMoved(from)],
                    button(from, true, held),
                    moved(from + (to - from) / 2.0),
                    moved(to),
                    button(to, false, held),
                ]);
                Input::Nothing
            }
            Step::DragTab(drag) => {
                let (from, to) = tab_drag(ctx, app, drag)?;
                self.queued.extend([
                    vec![Event::PointerMoved(from)],
                    button(from, true, Modifiers::NONE),
                    vec![Event::PointerMoved(from + (to - from) / 2.0)],
                    vec![Event::PointerMoved(to)],
                    button(to, false, Modifiers::NONE),
                ]);
                Input::Nothing
            }
            Step::DropFiles(paths) => Input::Drop(
                paths
                    .iter()
                    .map(|path| self.root.join(probe::native(path)))
                    .collect(),
            ),
            Step::Git(args) => {
                run_git(&self.root, args)?;
                Input::Nothing
            }
            Step::Caret(position) => {
                let tab = app
                    .active
                    .and_then(|index| app.tabs.get_mut(index))
                    .ok_or("`caret` needs an open tab")?;
                tab.jump_to(probe::offset(&tab.text, *position));
                Input::Nothing
            }
            Step::DeleteFile(path) => {
                delete_file(&self.root, path)?;
                Input::Nothing
            }
            Step::WriteFile { path, text } => {
                write_file(&self.root, path, text)?;
                Input::Nothing
            }
        })
    }

    /// Check a waiting `expect` step against the frame just drawn, with the widgets on it when
    /// the driver can tell.
    pub fn after_frame(&mut self, app: &App, ctx: &Context, now: f64, screen: Option<&dyn Screen>) {
        let (Some(since), Some(Step::Expect(expect))) =
            (self.waiting_since, self.scenario.steps.get(self.next))
        else {
            return;
        };
        let state = State::of(app, ctx);
        let mut problems = state.mismatches(expect, &self.root);
        if let Some(clipboard) = &expect.clipboard
            && self.clipboard != *clipboard
        {
            problems.push(format!(
                "clipboard is {:?}, expected {clipboard:?}",
                self.clipboard
            ));
        }
        if let Some(label) = &expect.visible {
            match screen {
                Some(screen) if screen.visible(label) => {}
                Some(_) => problems.push(format!("no widget labelled {label:?} on screen")),
                None => problems.push("`visible` runs only headless".into()),
            }
        }
        if let Some(label) = &expect.hidden {
            match screen {
                Some(screen) if !screen.visible(label) => {}
                Some(_) => problems.push(format!("a widget labelled {label:?} is on screen")),
                None => problems.push("`hidden` runs only headless".into()),
            }
        }
        for (label, expected) in &expect.values {
            match screen.map(|screen| screen.value(label)) {
                Some(Some(value)) if value == *expected => {}
                Some(value) => problems.push(format!(
                    "the value of {label:?} is {value:?}, expected {expected:?}"
                )),
                None => problems.push("`values` runs only headless".into()),
            }
        }
        if problems.is_empty() {
            self.next += 1;
            self.waiting_since = None;
        } else if (now - since) * 1000.0 >= expect.timeout_ms as f64 {
            self.failure = Some(Failure {
                step: self.next + 1,
                problems,
                state: Some(state),
                labels: Vec::new(),
            });
        }
    }
}

/// Files as egui reports them when they are dropped on the window.
pub fn dropped(paths: Vec<PathBuf>) -> Vec<egui::DroppedFileHandle> {
    #[derive(Debug)]
    struct Dropped(PathBuf);

    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            fs::read(&self.0).map_err(|e| e.to_string())
        }
    }

    paths
        .into_iter()
        .map(|path| Arc::new(Dropped(path)) as egui::DroppedFileHandle)
        .collect()
}

/// Carry out a `git` step; with `!` first, the command must fail.
fn run_git(root: &Path, args: &[String]) -> Result<(), String> {
    let (must_fail, args) = match args.split_first() {
        Some((first, rest)) if first == "!" => (true, rest),
        _ => (false, args),
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match probe::git(root, &args) {
        Err(error) if !must_fail => Err(error),
        Ok(_) if must_fail => Err(format!("git {} did not fail", args.join(" "))),
        _ => Ok(()),
    }
}

fn write_file(root: &Path, path: &Path, text: &str) -> Result<(), String> {
    write(&root.join(probe::native(path)), text)
        .map_err(|error| format!("writing {}: {error}", path.display()))
}

fn delete_file(root: &Path, path: &Path) -> Result<(), String> {
    std::fs::remove_file(root.join(probe::native(path)))
        .map_err(|error| format!("deleting {}: {error}", path.display()))
}

/// Where a dragged tab is picked up, and where it is let go.
fn tab_drag(
    ctx: &egui::Context,
    app: &App,
    drag: &scenario::DragTab,
) -> Result<(egui::Pos2, egui::Pos2), String> {
    use crate::panes::Side;
    let id = crate::ui::editor::tab_rect_id(app.panes.focused(), &probe::native(&drag.file));
    let tab: egui::Rect = ctx
        .data(|data| data.get_temp(id))
        .ok_or_else(|| format!("no tab of {} to drag", drag.file.display()))?;
    let pane = drag.pane.checked_sub(1);
    let (_, pane) = pane
        .and_then(|index| app.pane_rects.get(index))
        .ok_or_else(|| format!("there is no pane {}", drag.pane))?;
    let at = match drag.side {
        None => egui::vec2(0.5, 0.5),
        Some(Side::Left) => egui::vec2(0.05, 0.5),
        Some(Side::Right) => egui::vec2(0.95, 0.5),
        Some(Side::Up) => egui::vec2(0.5, 0.2),
        Some(Side::Down) => egui::vec2(0.5, 0.95),
    };
    // Beside the close button.
    Ok((
        tab.left_center() + egui::vec2(20.0, 0.0),
        pane.lerp_inside(at),
    ))
}

/// Where a place in the text the editor shows is on screen.
fn text_position(ctx: &Context, at: [usize; 2]) -> Result<egui::Pos2, String> {
    let layout = Layout::load(ctx).ok_or("pointing at text needs an open editor")?;
    let position = layout.position(probe::offset(layout.text(), at));
    if ctx.content_rect().contains(position) {
        Ok(position)
    } else {
        Err(format!("{at:?} is scrolled out of the window"))
    }
}

/// One frame's events for pressing or releasing the left button.
fn button(pos: egui::Pos2, pressed: bool, modifiers: Modifiers) -> Vec<Event> {
    vec![
        Event::ModifiersChanged(modifiers),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        },
    ]
}

/// The default preferences with the scenario's changes.
///
/// # Errors
///
/// Fails on a name or value that the preferences do not have.
pub fn preferences(scenario: &Scenario) -> Result<Preferences, String> {
    let invalid = |error: serde_json::Error| format!("preferences: {error}");
    let mut value = serde_json::to_value(Preferences::default()).map_err(invalid)?;
    for (name, set) in &scenario.preferences {
        let current = value
            .get_mut(name)
            .ok_or_else(|| format!("preferences: no {name:?}"))?;
        current.clone_from(set);
    }
    serde_json::from_value(value).map_err(invalid)
}

fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)
}

/// A fresh copy of a scenario's fixture, with the stand-ins for outside programs running.
pub struct Project {
    /// The canonical path of the copy.
    pub root: PathBuf,
    // In this order: the programs stop before the folder they work in goes away.
    _fakes: Fakes,
    _dir: tempfile::TempDir,
}

/// Copy the scenario's fixture to a temporary folder and start its stand-ins.
///
/// # Errors
///
/// Fails when the fixture is missing or cannot be copied, or `git` fails.
pub fn prepare_project(file: &Path, scenario: &Scenario) -> Result<Project, String> {
    let fixture = fixture_dir(file, &scenario.fixture).map_err(|e| e.to_string())?;
    let project = tempfile::tempdir().map_err(|e| e.to_string())?;
    copy_fixture(&fixture, project.path()).map_err(|e| e.to_string())?;
    let root = dunce::canonicalize(project.path()).map_err(|e| e.to_string())?;
    let (fakes, http) = fakes::start(file, scenario, &root)?;
    for (path, text) in &scenario.files {
        write(
            &root.join(probe::native(path)),
            &text
                .replace("${HTTP}", &http)
                .replace("${WS}", &http.replacen("http://", "ws://", 1)),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    for (path, (text, count)) in &scenario.repeated_files {
        let copies = (1..=*count).map(|number| text.replace("${N}", &number.to_string()));
        write(&root.join(probe::native(path)), &copies.collect::<String>())
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if scenario.git {
        init_git(&root)?;
    }
    for step in &scenario.setup {
        match step {
            Step::Git(args) => run_git(&root, args)?,
            Step::WriteFile { path, text } => write_file(&root, path, text)?,
            _ => return Err("`setup` takes only `git` and `write_file` steps".into()),
        }
    }
    Ok(Project {
        root,
        _fakes: fakes,
        _dir: project,
    })
}

fn init_git(root: &Path) -> Result<(), String> {
    let commands: [&[&str]; 3] = [
        &["init", "--quiet", "--initial-branch=main"],
        &["add", "--all"],
        &["commit", "--quiet", "--message=fixture"],
    ];
    for args in commands {
        probe::git(root, args)?;
    }
    // The app commits with the repository's own identity and settings.
    for (name, value) in [
        ("user.name", "Neruvik QA"),
        ("user.email", "qa@neruvik.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        probe::git(root, &["config", name, value])?;
    }
    Ok(())
}

/// Whether a run's result is what the scenario asks for: a pass, or a failure while it
/// carries a known issue. The problem to report otherwise.
pub fn verdict(report: &Report, known_issue: Option<&str>) -> Result<(), String> {
    match (report.passed, known_issue) {
        (true, None) | (false, Some(_)) => Ok(()),
        (false, None) => Err(serde_json::to_string_pretty(report).unwrap_or_default()),
        (true, Some(issue)) => Err(format!(
            "{} passes now: the known issue ({issue}) looks fixed, remove `known_issue`",
            report.file.display()
        )),
    }
}

/// The fixture folder a scenario names: `fixtures/<name>` beside the nearest ancestor
/// folder of the scenario file that has one.
///
/// # Errors
///
/// Fails when no ancestor has the fixture.
pub fn fixture_dir(scenario_file: &Path, name: &str) -> io::Result<PathBuf> {
    scenario_file
        .ancestors()
        .skip(1)
        .map(|dir| dir.join("fixtures").join(name))
        .find(|dir| dir.is_dir())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("fixture {name:?} for {}", scenario_file.display()),
            )
        })
}

/// Copy a fixture into `target`, file by file.
///
/// # Errors
///
/// Fails when a file cannot be read or written.
pub fn copy_fixture(from: &Path, target: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            fs::create_dir_all(&destination)?;
            copy_fixture(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

/// Every scenario file under `dir`, sorted, so runs go in a stable order.
///
/// # Errors
///
/// Fails when a folder cannot be read.
pub fn scenario_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}
