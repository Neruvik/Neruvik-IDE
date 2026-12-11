//! Steps through a scenario one frame at a time. The same runner serves the headless
//! driver in `cargo test` and the live driver in the real window: before a frame it says
//! what input to send, after it checks what the app shows.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use egui::os::OperatingSystem;
use egui::Event;
use serde::Serialize;

use super::probe::{self, State};
use super::scenario::{self, Mode, Scenario, Step};
use crate::App;

/// What the driver sends in the next frame.
#[derive(Debug, PartialEq)]
pub enum Input {
    Nothing,
    Events(Vec<Event>),
    /// Click the widget with this accessible label.
    Click(String),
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
            waiting_since: None,
            clipboard: String::new(),
            failure: None,
        }
    }

    pub fn done(&self) -> bool {
        self.failure.is_some() || (self.next >= self.scenario.steps.len() && self.settle == 0)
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
    pub fn fail(&mut self, problem: String, app: Option<&App>) {
        if self.failure.is_none() {
            self.failure = Some(Failure {
                step: self.next + 1,
                problems: vec![problem],
                state: app.map(State::of),
            });
        }
    }

    /// Carry out the next step that needs no frame of its own and say what input the
    /// coming frame should carry.
    pub fn before_frame(&mut self, app: &mut App, now: f64) -> Input {
        if self.done() {
            return Input::Nothing;
        }
        if self.settle > 0 {
            self.settle -= 1;
            return Input::Nothing;
        }
        let Some(step) = self.scenario.steps.get(self.next) else {
            return Input::Nothing;
        };
        let input = match step {
            Step::Expect(_) => {
                self.waiting_since.get_or_insert(now);
                return Input::Nothing;
            }
            Step::Frames(frames) => {
                self.settle = *frames;
                Input::Nothing
            }
            Step::Open(path) => {
                app.open_tab(&probe::native(path));
                Input::Nothing
            }
            Step::Keys(keys) => match scenario::chords(keys, self.os) {
                Ok(chords) => Input::Events(
                    chords
                        .iter()
                        .flat_map(|chord| chord.events(&self.clipboard))
                        .collect(),
                ),
                Err(error) => {
                    self.fail(error, Some(app));
                    return Input::Nothing;
                }
            },
            Step::Type(text) => Input::Events(scenario::typed(text)),
            Step::WindowFocus(focused) => Input::WindowFocus(*focused),
            Step::Paste(text) => {
                self.clipboard.clone_from(text);
                Input::Events(vec![Event::Paste(text.clone())])
            }
            Step::Click(label) if self.mode == Mode::Headless => Input::Click(label.clone()),
            Step::Click(_) => {
                self.fail("`click` runs only headless".into(), Some(app));
                return Input::Nothing;
            }
            Step::Caret(position) => {
                if let Some(tab) = app.active.and_then(|index| app.tabs.get_mut(index)) {
                    tab.jump_to(probe::offset(&tab.text, *position));
                } else {
                    self.fail("`caret` needs an open tab".into(), Some(app));
                    return Input::Nothing;
                }
                Input::Nothing
            }
            Step::WriteFile { path, text } => {
                if let Err(error) = write(&self.root.join(probe::native(path)), text) {
                    self.fail(format!("writing {}: {error}", path.display()), Some(app));
                    return Input::Nothing;
                }
                Input::Nothing
            }
        };
        self.next += 1;
        // One frame for the input, one for what it set off, such as a queued jump.
        self.settle = self.settle.max(1);
        input
    }

    /// Check a waiting `expect` step against the frame just drawn. `visible` answers
    /// whether a labelled widget is on screen, when the driver can tell.
    pub fn after_frame(&mut self, app: &App, now: f64, visible: Option<&dyn Fn(&str) -> bool>) {
        let (Some(since), Some(Step::Expect(expect))) =
            (self.waiting_since, self.scenario.steps.get(self.next))
        else {
            return;
        };
        let state = State::of(app);
        let mut problems = state.mismatches(expect, &self.root);
        if let Some(clipboard) = &expect.clipboard {
            if self.clipboard != *clipboard {
                problems.push(format!(
                    "clipboard is {:?}, expected {clipboard:?}",
                    self.clipboard
                ));
            }
        }
        if let Some(label) = &expect.visible {
            match visible {
                Some(visible) if visible(label) => {}
                Some(_) => problems.push(format!("no widget labelled {label:?} on screen")),
                None => problems.push("`visible` runs only headless".into()),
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
            });
        }
    }
}

fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)
}

/// A fresh copy of the scenario's fixture in a temporary folder, and its canonical path.
///
/// # Errors
///
/// Fails when the fixture is missing or cannot be copied, or `git` fails.
pub fn prepare_project(
    file: &Path,
    scenario: &Scenario,
) -> Result<(tempfile::TempDir, PathBuf), String> {
    let fixture = fixture_dir(file, &scenario.fixture).map_err(|e| e.to_string())?;
    let project = tempfile::tempdir().map_err(|e| e.to_string())?;
    copy_fixture(&fixture, project.path()).map_err(|e| e.to_string())?;
    let root = dunce::canonicalize(project.path()).map_err(|e| e.to_string())?;
    if scenario.git {
        init_git(&root)?;
    }
    Ok((project, root))
}

fn init_git(root: &Path) -> Result<(), String> {
    let commands: [&[&str]; 3] = [
        &["init", "--quiet", "--initial-branch=main"],
        &["add", "--all"],
        &[
            "-c",
            "user.name=Neruvik QA",
            "-c",
            "user.email=qa@neruvik.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--message=fixture",
        ],
    ];
    for args in commands {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if !output.status.success() {
            return Err(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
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
