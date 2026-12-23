use super::{
    AgentTurn, App, Context, Dock, Frame, Location, Path, PathBuf, Range, RichText, RunConfig,
    Stream, Stroke, Ui, Value, byte_at, chrome, fixes, git, guard, hunks, language, map, name, pal,
    proposal, runs, specs, tools, trust, ui, usage, workspace,
};
use serde::Deserialize;
use std::borrow::Cow;

mod engine;
mod prompts;
mod stream;
mod work;

pub(crate) use engine::command;
pub use engine::{Access, ENGINES, Engine, choose};
pub use prompts::{context, conversation, execute_prompt};
use prompts::{fix_prompt, meaning_prompt};
pub use stream::{extract_json, feed, finish_feed};

pub const ATTEMPTS: usize = 3;
const CODE_LIMIT: usize = 12_000;

/// Conversation turns continue the CLI session; one-off jobs start fresh.
pub fn resumable(purpose: &Purpose) -> bool {
    matches!(
        purpose,
        Purpose::Chat | Purpose::Steps | Purpose::Propose(_) | Purpose::Execute | Purpose::Annotate
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Ask,
    Plan,
    Propose,
    Execute,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Ask, Self::Plan, Self::Propose, Self::Execute];

    pub fn title(self) -> Cow<'static, str> {
        match self {
            Self::Ask => t!("agent.mode.ask"),
            Self::Plan => t!("agent.mode.plan"),
            Self::Propose => t!("agent.mode.propose"),
            Self::Execute => t!("agent.mode.execute"),
        }
    }

    pub fn hint(self) -> Cow<'static, str> {
        match self {
            Self::Ask => t!("agent.hint.ask"),
            Self::Plan => t!("agent.hint.plan"),
            Self::Propose => t!("agent.hint.propose"),
            Self::Execute => t!("agent.hint.execute"),
        }
    }

    pub fn footer(self) -> Cow<'static, str> {
        match self {
            Self::Ask | Self::Plan => t!("agent.footer.read"),
            Self::Propose => t!("agent.footer.propose"),
            Self::Execute => t!("agent.footer.execute"),
        }
    }
}

/// The result of a git step that ran on a worker thread.
pub enum WorkJob {
    /// The snapshot before an Execute run; the agent starts once it is in.
    Snapshot {
        result: Result<String, String>,
        start: Box<PendingStart>,
    },
    Diff(Result<git::Diff, String>),
    Undo {
        work: Work,
        result: Result<(), String>,
    },
    Hunk {
        index: usize,
        hunk: hunks::Hunk,
        result: Result<(), String>,
    },
    /// The project compared with the snapshot taken before an Execute run.
    Review {
        before: String,
        result: Result<(Vec<git::Change>, String), String>,
        /// Ask the agent to describe the changes once they are in.
        annotate: bool,
    },
}

/// What happens on the UI thread once the Execute run has started, or failed to start.
pub enum Followup {
    /// A message from the composer or the queue: it goes back to the composer on failure.
    Prompt(Box<Queued>),
    /// A failed command was handed over: hide the bar that offered it.
    FailedCommand,
    /// Show the agent panel.
    ShowAgent,
    /// The conflict view was handed over: close it.
    Conflict,
}

/// An Execute run waiting for its snapshot, which is taken on a worker thread.
pub struct PendingStart {
    label: String,
    request: String,
    images: Vec<crate::images::Image>,
    root: PathBuf,
    then: Followup,
}

/// The agent's work in the Execute mode, between the snapshots before and after it.
pub struct Work {
    pub before: String,
    pub changes: Vec<git::Change>,
    pub error: Option<String>,
    /// The changes hunk by hunk, for the review that keeps or reverts each.
    pub hunks: Vec<hunks::Hunk>,
    /// Secrets and risky lines the guard found in the changes.
    pub findings: Vec<guard::Finding>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Chip {
    File(PathBuf),
    Output,
}

#[derive(Clone, PartialEq)]
pub enum Purpose {
    Chat,
    Steps,
    Propose(String),
    Explain,
    Map,
    Meaning(String),
    Plan(PathBuf),
    Task(specs::TaskRef),
    Fix,
    /// Work done directly in the project, with a snapshot to review or undo.
    Execute,
    /// Why each hunk of the work was made, asked in the session that made it.
    Annotate,
}

pub struct FixLoop {
    pub config: RunConfig,
    pub attempt: usize,
    pub running: bool,
    pub task: Option<specs::TaskRef>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Place {
    pub path: String,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub reason: String,
}

/// A message written while the agent was busy, with what was attached to it.
pub struct Queued {
    pub prompt: String,
    pub mode: Mode,
    pub images: Vec<crate::images::Image>,
    pub attachment: Option<crate::execution::Attachment>,
}

#[derive(Default)]
pub struct Views {
    pub map_open: bool,
    pub map: Option<map::ProjectMap>,
    pub map_error: Option<String>,
    /// The list instead of the graph, the graph's layout, and the question typed in
    /// the map window.
    pub map_list: bool,
    pub map_graph: crate::map_graph::Graph,
    pub map_question: String,
    /// Commits since the map was made, when git can tell.
    pub map_behind: Option<usize>,
    pub meaning: Option<(String, Vec<Place>)>,
    pub meaning_error: Option<String>,
    pub explain_open: bool,
    pub failed_run: Option<String>,
    /// The last command from the Commands tab, when it failed.
    pub failed_command: Option<String>,
}

impl App {
    pub(super) fn start_agent(
        &mut self,
        label: String,
        request: String,
        access: Access,
        purpose: Purpose,
        ctx: &Context,
    ) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        if self.agent_job.is_some() {
            self.status = t!("agent.busy").into_owned();
            return false;
        }
        let engine = match choose(&workspace.settings.agent) {
            Ok(engine) => engine,
            Err(error) => {
                self.status.clone_from(&error);
                return false;
            }
        };
        if engine == Engine::Codex && !self.outgoing_images.is_empty() {
            self.status = t!("agent.codex_no_images").into_owned();
            return false;
        }
        if let Some(message) =
            usage::over_budget(&self.usage_today, workspace.settings.agent_budget)
        {
            self.status = message;
            return false;
        }
        if self.agent_turns.len() >= 40 {
            self.agent_turns.remove(0);
        }
        if purpose != Purpose::Explain {
            self.agent = true;
            self.agent_activity = false;
        }
        let purpose_is_map = purpose == Purpose::Map;
        let resume = resumable(&purpose)
            .then(|| {
                self.agent_threads
                    .get(&(self.agent_session, engine))
                    .cloned()
            })
            .flatten();
        self.agent_turns.push(AgentTurn {
            session: self.agent_session,
            prompt: label,
            attachment: None,
            answer: String::new(),
            result: None,
            purpose,
            engine: engine.name(),
            access,
            pending: String::new(),
            steps: Vec::new(),
            thread: None,
            usage: None,
            images: 0,
            asks: Vec::new(),
            answered: false,
        });
        let command = command(
            engine,
            access,
            workspace.root(),
            resume.as_deref(),
            &workspace.trust,
        );
        // A new session starts from the project map; a resumed one has it already, and
        // a new map is made from the code alone.
        let request = match (&self.views.map, resume.is_none(), purpose_is_map) {
            (Some(map), true, false) if !map.modules.is_empty() => format!(
                "{}\n\n---\n\n{request}",
                map::agent_context(map, self.views.map_behind)
            ),
            _ => request,
        };
        let images = std::mem::take(&mut self.outgoing_images);
        if let Some(turn) = self.agent_turns.last_mut() {
            turn.images = images.len();
        }
        self.agent_job = Some(match engine {
            // Claude talks over stream-json: pictures go in the message, and Neruvik answers
            // permission questions on the same input.
            Engine::Claude => {
                workspace::converse(command, crate::images::user_message(&request, &images), ctx)
            }
            Engine::Codex => workspace::ask(command, request, ctx),
        });
        true
    }

    pub(super) fn agent_finished(&mut self, ctx: &Context) {
        let Some(turn) = self.agent_turns.last() else {
            return;
        };
        let success = turn
            .result
            .as_ref()
            .is_some_and(crate::workspace::JobResult::success);
        let purpose = turn.purpose.clone();
        let answer = turn.answer.clone();
        match purpose {
            Purpose::Execute => {
                self.review_work(ctx, true);
            }
            Purpose::Annotate if success => self.notes_arrived(&answer),
            Purpose::Chat | Purpose::Explain | Purpose::Steps => {}
            Purpose::Propose(request) if success => {
                let parsed = self
                    .workspace
                    .as_ref()
                    .map(|workspace| proposal::parse(workspace.root(), &request, &answer));
                match parsed {
                    Some(Ok(proposal)) => self.show_proposal(proposal),
                    Some(Err(error)) => {
                        if let Some(turn) = self.agent_turns.last_mut() {
                            turn.result = Some(crate::workspace::JobResult::Failed(error));
                        }
                    }
                    None => {}
                }
            }
            Purpose::Map if success => self.map_arrived(&answer),
            Purpose::Meaning(query) if success => match extract_json::<Vec<Place>>(&answer) {
                Ok(places) => {
                    self.views.meaning = Some((query, places));
                    self.views.meaning_error = None;
                }
                Err(error) => self.views.meaning_error = Some(error),
            },
            Purpose::Plan(spec) if success => match extract_json::<Vec<String>>(&answer) {
                Ok(tasks) if !tasks.is_empty() => self.add_spec_tasks(&spec, &tasks),
                Ok(_) => self.status = t!("agent.no_tasks").into_owned(),
                Err(error) => self.status = error,
            },
            Purpose::Task(task) if success => {
                self.git.wanted = true;
                let config = self.verification(&task);
                match config {
                    Some(config) => self.start_fix_loop(&config, Some(task), true, ctx),
                    None => self.mark_spec_task(&task, true),
                }
            }
            Purpose::Fix if success => {
                self.git.wanted = true;
                if let Some(fix) = &mut self.fix {
                    fix.running = true;
                    let config = fix.config.clone();
                    self.launch_for_fix(&config, ctx);
                }
            }
            _ => {
                self.fix = None;
                if !matches!(
                    purpose,
                    Purpose::Chat
                        | Purpose::Explain
                        | Purpose::Steps
                        | Purpose::Propose(_)
                        | Purpose::Annotate
                ) {
                    self.status = t!("agent.failed").into_owned();
                }
            }
        }
    }

    fn launch_for_fix(&mut self, config: &RunConfig, ctx: &Context) {
        if self.execution.active.is_some() {
            self.status = t!("agent.stop_run_first").into_owned();
            self.fix = None;
            return;
        }
        let variables = self.variables();
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        match runs::launch(&root, config, &variables, ctx) {
            Ok(job) => {
                self.execution.start(Stream::Output, job, &config.name);
                self.dock = Some(Dock::Process(Stream::Output));
            }
            Err(error) => {
                self.status = format!("{}: {error}", config.name);
                self.fix = None;
            }
        }
    }

    pub(super) fn start_fix_loop(
        &mut self,
        config: &RunConfig,
        task: Option<specs::TaskRef>,
        run_first: bool,
        ctx: &Context,
    ) {
        self.views.failed_run = None;
        self.fix = Some(FixLoop {
            config: config.clone(),
            attempt: 0,
            running: run_first,
            task,
        });
        if run_first {
            self.launch_for_fix(config, ctx);
        } else {
            self.request_fix(ctx);
        }
    }

    fn request_fix(&mut self, ctx: &Context) {
        let Some(fix) = &mut self.fix else {
            return;
        };
        fix.attempt += 1;
        fix.running = false;
        let label = t!(
            "agent.fix.label",
            name = fix.config.name,
            attempt = fix.attempt,
            max = ATTEMPTS
        )
        .into_owned();
        let task = fix.task.as_ref().map(|task| task.text.clone());
        let request = fix_prompt(
            &fix.config,
            self.execution.log(Stream::Output),
            task.as_deref(),
        );
        if !self.start_agent(label, request, Access::Edit, Purpose::Fix, ctx) {
            self.fix = None;
        }
    }

    pub(super) fn run_finished(&mut self, result: &crate::workspace::JobResult, ctx: &Context) {
        let success = result.success();
        let Some(fix) = self.fix.as_ref().filter(|fix| fix.running) else {
            let current = self
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.runs.get(self.task))
                .map(|config| config.name.clone());
            self.views.failed_run = current.filter(|_| !success);
            return;
        };
        let name = fix.config.name.clone();
        let attempts = fix.attempt;
        if success {
            let task = self.fix.take().and_then(|fix| fix.task);
            self.status = if attempts == 0 {
                t!("agent.fix.passes", name = name).into_owned()
            } else {
                t!("agent.fix.passes_after", name = name, attempts = attempts).into_owned()
            };
            if let Some(task) = task {
                self.mark_spec_task(&task, true);
            }
        } else if attempts >= ATTEMPTS {
            self.fix = None;
            self.views.failed_run = Some(name.clone());
            self.status = t!("agent.fix.gave_up", name = name, max = ATTEMPTS).into_owned();
        } else {
            self.request_fix(ctx);
        }
    }

    pub(super) fn fix_current_run(&mut self, run_first: bool, ctx: &Context) {
        let Some(config) = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.runs.get(self.task).cloned())
        else {
            self.status = t!("agent.fix.no_config").into_owned();
            return;
        };
        self.start_fix_loop(&config, None, run_first, ctx);
    }

    pub(super) fn fix_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut stop = false;
        let mut start = false;
        if let Some(fix) = &self.fix {
            ui.horizontal(|ui| {
                ui.spinner();
                let text = if fix.running {
                    t!("agent.fix.running", name = fix.config.name).into_owned()
                } else {
                    t!("agent.fix.fixing", attempt = fix.attempt, max = ATTEMPTS).into_owned()
                };
                ui.label(RichText::new(text).color(pal().accent));
                stop = ui.button(t!("agent.fix.stop")).clicked();
            });
        } else if let Some(name) = &self.views.failed_run {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("agent.fix.run_failed", name = name)).color(pal().amber));
                start = ui
                    .add_enabled(
                        self.agent_job.is_none(),
                        egui::Button::new(t!("agent.fix.button")),
                    )
                    .on_hover_text(t!("agent.fix.button.tooltip"))
                    .clicked();
            });
        }
        if stop {
            self.fix = None;
            self.agent_job = None;
            if let Some(turn) = self
                .agent_turns
                .last_mut()
                .filter(|turn| turn.result.is_none())
            {
                turn.result = Some(crate::workspace::JobResult::Failed(
                    t!("job.stopped_sentence").into_owned(),
                ));
            }
            self.execution.stop();
        }
        if start {
            self.fix_current_run(false, ctx);
        }
    }

    pub(super) fn fix_problems(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let mut lines = Vec::new();
        for (uri, diagnostic) in self.diagnostic_entries() {
            if diagnostic.value["severity"]
                .as_u64()
                .is_some_and(|severity| severity > 1)
            {
                continue;
            }
            lines.push(fixes::problem_line(workspace.root(), uri, diagnostic.value));
        }
        if lines.is_empty() {
            self.status = t!("agent.fix.no_errors").into_owned();
            return;
        }
        lines.truncate(30);
        self.fix_error(&fixes::Source::Problems(lines), "", ctx);
    }

    pub(super) fn explain_selection(&mut self, index: usize, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let id = ui::editor::editor_id(Some(workspace.root()), &tab.relative);
        let range = ui::editor::editor_selection(ctx, id, &tab.view)
            .filter(|(anchor, head)| anchor != head)
            .map(|(anchor, head)| (anchor.min(head), anchor.max(head)));
        let (code, first, selected) = match range {
            Some((start, end)) => {
                let code = &tab.text[byte_at(&tab.text, start)..byte_at(&tab.text, end)];
                let first = language::position(&tab.text, start).line + 1;
                (code, first, true)
            }
            None => (tab.text.as_str(), 1, false),
        };
        let code: String = code.chars().take(CODE_LIMIT).collect();
        let last = first + code.bytes().filter(|byte| *byte == b'\n').count();
        let path = tab.relative.display().to_string();
        let request = format!(
            "Explain in {language} what this code does and how it fits into the rest of the project. Be concise: first a one-sentence summary, \
then the most important details and any pitfalls. You may look at other project files.\n\n{path} (lines {first}-{last}):\n```\n{code}\n```",
            language = crate::i18n::answer_language()
        );
        let label = if selected {
            t!(
                "agent.explain.selection",
                name = name(&tab.relative),
                first = first,
                last = last
            )
        } else {
            t!(
                "agent.explain.file",
                name = name(&tab.relative),
                first = first,
                last = last
            )
        }
        .into_owned();
        if self.start_agent(label, request, Access::Read, Purpose::Explain, ctx) {
            self.views.explain_open = true;
        }
    }

    pub(super) fn search_meaning(&mut self, query: String, ctx: &Context) {
        self.views.meaning = Some((query.clone(), Vec::new()));
        self.views.meaning_error = None;
        self.start_agent(
            t!("agent.meaning.label", query = query).into_owned(),
            meaning_prompt(&query),
            Access::Read,
            Purpose::Meaning(query),
            ctx,
        );
    }

    pub(super) fn agent_running(&self, purpose: &Purpose) -> bool {
        self.agent_job.is_some()
            && self
                .agent_turns
                .last()
                .is_some_and(|turn| &turn.purpose == purpose)
    }

    pub(super) fn open_place(&mut self, path: &str, line: u32) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Ok(uri) = url::Url::from_file_path(root.join(path)) else {
            return;
        };
        let position = language::Position {
            line: line.saturating_sub(1) as usize,
            character: 0,
        };
        self.navigate(&Location {
            uri,
            range: Range {
                start: position,
                end: position,
            },
        });
    }

    pub(super) fn agent_windows(&mut self, ctx: &Context) {
        self.map_window(ctx);
        self.meaning_window(ctx);
        self.explain_window(ctx);
    }

    fn meaning_window(&mut self, ctx: &Context) {
        let Some((query, places)) = &self.views.meaning else {
            return;
        };
        let mut open = true;
        let mut target = None;
        let busy = self.agent_running(&Purpose::Meaning(query.clone()));
        egui::Window::new(t!("agent.meaning.window", query = query))
            .id(egui::Id::unique("meaning-search"))
            .open(&mut open)
            .default_size([560.0, 420.0])
            .collapsible(false)
            .show(ctx, |ui| {
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t!("agent.meaning.searching")).color(pal().muted));
                    });
                } else if let Some(error) = &self.views.meaning_error {
                    ui.label(RichText::new(error).color(pal().error));
                } else if places.is_empty() {
                    ui.label(RichText::new(t!("agent.meaning.none")).color(pal().muted));
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for place in places {
                        let response = Frame::new()
                            .fill(pal().card)
                            .corner_radius(8.0)
                            .inner_margin(9.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!("{}:{}", place.path, place.line))
                                        .monospace()
                                        .color(pal().accent),
                                );
                                ui.add(egui::Label::new(&place.reason).wrap());
                            })
                            .response
                            .interact(egui::Sense::click());
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            target = Some((place.path.clone(), place.line));
                        }
                        ui.add_space(5.0);
                    }
                });
            });
        if !open {
            self.views.meaning = None;
        }
        if let Some((path, line)) = target {
            self.open_place(&path, line);
        }
    }

    fn explain_window(&mut self, ctx: &Context) {
        if !self.views.explain_open {
            return;
        }
        let Some(turn) = self
            .agent_turns
            .iter()
            .rev()
            .find(|turn| turn.purpose == Purpose::Explain)
        else {
            return;
        };
        let mut open = true;
        egui::Window::new(t!("agent.explain.window"))
            .id(egui::Id::unique("explain"))
            .open(&mut open)
            .default_size([480.0, 360.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(RichText::new(&turn.prompt).color(pal().muted).size(12.0));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if !turn.answer.trim().is_empty() {
                        ui.add(egui::Label::new(turn.answer.trim()).selectable(true).wrap());
                    }
                    match turn.result.as_ref() {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(turn.engine).color(pal().muted));
                            });
                        }
                        Some(status) if !status.success() => {
                            ui.label(RichText::new(status.to_string()).color(pal().amber));
                        }
                        Some(_) => {}
                    }
                });
            });
        self.views.explain_open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    use std::time::{Duration, Instant};

    pub(super) fn turn(session: u32, prompt: &str, answer: &str, ok: bool) -> AgentTurn {
        AgentTurn {
            session,
            prompt: prompt.into(),
            attachment: None,
            purpose: Purpose::Chat,
            engine: "Claude Code",
            access: Access::Read,
            pending: String::new(),
            steps: Vec::new(),
            thread: None,
            usage: None,
            images: 0,
            asks: Vec::new(),
            answered: false,
            answer: answer.into(),
            result: Some(if ok {
                crate::workspace::JobResult::Exited(std::process::ExitStatus::default())
            } else {
                crate::workspace::JobResult::Failed("Zakończono: 1".into())
            }),
        }
    }

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta (claude lub codex)"]
    fn fix_loop_repairs_a_failing_test_with_the_installed_agent() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(
            root.join("calc.py"),
            "def discount(total, percent):\n    return total - percent\n",
        )?;
        fs::write(
            root.join("test_calc.py"),
            "import unittest\nfrom calc import discount\n\nclass T(unittest.TestCase):\n    def test_ten_percent(self):\n        self.assertEqual(discount(200, 10), 180)\n",
        )?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.workspace.as_mut().unwrap().runs = vec![RunConfig {
            name: "Testy".into(),
            program: "python3".into(),
            args: "-m unittest -q".into(),
            ..RunConfig::default()
        }];
        app.task = 0;
        app.fix_current_run(true, &ctx);
        let deadline = Instant::now() + Duration::from_secs(300);
        while (app.fix.is_some() || app.agent_job.is_some() || app.execution.active.is_some())
            && Instant::now() < deadline
        {
            app.poll(&ctx);
            std::thread::sleep(Duration::from_millis(50));
        }
        for turn in &app.agent_turns {
            println!(
                "{} [{}]\n{}\n{:?}",
                turn.prompt, turn.engine, turn.answer, turn.result
            );
        }
        println!("status: {}", app.status);
        assert!(
            app.status.contains("passes after the agent"),
            "{}",
            app.status
        );
        assert!(fs::read_to_string(root.join("calc.py"))?.contains("100"));
        Ok(())
    }

    fn drive(app: &mut App, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while (app.fix.is_some() || app.agent_job.is_some() || app.execution.active.is_some())
            && Instant::now() < deadline
        {
            app.poll(ctx);
            std::thread::sleep(Duration::from_millis(50));
        }
        let turn = app.agent_turns.last().unwrap();
        println!("== {} [{:?}]\n{}", turn.prompt, turn.result, turn.answer);
    }

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta (claude lub codex)"]
    fn spec_plan_task_map_and_meaning_with_the_installed_agent() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(
            root.join("shop.py"),
            "def total(prices):\n    return sum(prices)\n",
        )?;
        fs::write(
            root.join("test_shop.py"),
            "import unittest\nfrom shop import total\n\nclass T(unittest.TestCase):\n    def test_total(self):\n        self.assertEqual(total([1, 2]), 3)\n",
        )?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.workspace.as_mut().unwrap().runs = vec![RunConfig {
            name: "Testy".into(),
            program: "python3".into(),
            args: "-m unittest -q".into(),
            ..RunConfig::default()
        }];
        let spec = PathBuf::from(".neruvik/specs/vat.md");
        fs::create_dir_all(root.join(".neruvik/specs"))?;
        fs::write(
            root.join(&spec),
            "# VAT\n\n## Cel\n\nFunkcja gross(net) w shop.py zwraca kwotę brutto z 23% VAT, zaokrągloną do 2 miejsc. Bez zmian w innych funkcjach. Najwyżej 2 zadania.\n\n## Zadania\n\n",
        )?;
        let text = fs::read_to_string(root.join(&spec))?;
        app.start_agent(
            "plan".into(),
            specs::plan_prompt(&text),
            Access::Read,
            Purpose::Plan(spec.clone()),
            &ctx,
        );
        drive(&mut app, &ctx);
        let planned = specs::tasks(&fs::read_to_string(root.join(&spec))?);
        assert!(!planned.is_empty(), "{}", app.status);
        let first = &planned[0];
        let task = specs::TaskRef {
            spec: spec.clone(),
            line: first.line,
            text: first.text.clone(),
        };
        let text = fs::read_to_string(root.join(&spec))?;
        app.start_agent(
            "task".into(),
            specs::task_prompt(&text, &first.text),
            Access::Edit,
            Purpose::Task(task),
            &ctx,
        );
        drive(&mut app, &ctx);
        println!("status: {}", app.status);
        let after = specs::tasks(&fs::read_to_string(root.join(&spec))?);
        assert!(after[0].done, "{}", app.status);
        assert!(fs::read_to_string(root.join("shop.py"))?.contains("def gross"));

        app.generate_map(&ctx);
        drive(&mut app, &ctx);
        let map = app.views.map.clone().expect("mapa");
        assert!(!map.modules.is_empty() && root.join(".neruvik/map.json").is_file());

        app.search_meaning("liczenie podatku".into(), &ctx);
        drive(&mut app, &ctx);
        let (_, places) = app.views.meaning.clone().unwrap();
        assert!(
            places.iter().any(|place| place.path.ends_with("shop.py")),
            "{:?}",
            app.views.meaning_error
        );
        Ok(())
    }
}
