use super::{
    AgentTurn, App, Context, Location, Path, PathBuf, Range, RichText, RunConfig, Ui, Value,
    byte_at, fixes, git, guard, hunks, language, map, name, pal, proposal, runs, specs, tools,
    trust, ui, usage, workspace,
};
use crate::execution::{Key, RunId};
use std::borrow::Cow;

mod engine;
mod fix;
mod prompts;
mod quick;
mod stream;
mod windows;
mod work;

pub use engine::{Access, ENGINES, Engine, choose};
pub(crate) use engine::{command, command_with};
pub use fix::{ATTEMPTS, FixLoop};
pub(crate) use prompts::context;
pub use prompts::{conversation, execute_prompt};
use prompts::{fix_prompt, meaning_prompt};
pub(crate) use quick::QuickSettings;
pub use stream::{Step, extract_json, feed, finish_feed};
pub use windows::Place;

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
    /// The output of a run.
    Output {
        run: RunId,
        name: String,
        /// Its end, once the tab of the run was closed or has another run.
        kept: Option<String>,
    },
}

impl Chip {
    /// The output of this run goes away: the chip keeps what the agent would get.
    pub(crate) fn keep(&mut self, gone: RunId, log: &str) {
        if let Self::Output { run, kept, .. } = self
            && *run == gone
            && kept.is_none()
        {
            *kept = Some(prompts::output_tail(log).to_owned());
        }
    }

    pub(crate) fn is_output_of(&self, id: RunId) -> bool {
        matches!(self, Self::Output { run, .. } if *run == id)
    }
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
        self.start_agent_with(label, request, access, purpose, ctx, None)
    }

    fn start_agent_with(
        &mut self,
        label: String,
        request: String,
        access: Access,
        purpose: Purpose,
        ctx: &Context,
        once: Option<&QuickSettings>,
    ) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        if self.agent_job.is_some() {
            self.status = t!("agent.busy").into_owned();
            return false;
        }
        let quick = match purpose {
            Purpose::Explain | Purpose::Meaning(_) => {
                Some(once.unwrap_or(&self.preferences.quick_agent))
            }
            _ => None,
        };
        let project = workspace.settings.agent.as_str();
        let engine = match choose(quick.map_or(project, |settings| settings.client(project))) {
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
            self.panels.show(crate::tool_windows::Panel::Agent);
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
            started: std::time::Instant::now(),
            took: None,
            shown: crate::preview::Answer::default(),
            thread: None,
            usage: None,
            images: 0,
            asks: Vec::new(),
            answered: false,
        });
        let command = command_with(
            engine,
            access,
            workspace.root(),
            resume.as_deref(),
            &workspace.trust,
            quick,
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
                    Some(config) => {
                        let key = Key::Config(runs::Chosen::of(&config));
                        self.run_and_fix(key, config, Some(task), ctx);
                    }
                    None => self.mark_spec_task(&task, true),
                }
            }
            Purpose::Fix if success => {
                self.git.wanted = true;
                self.run_fixed(ctx);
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

    pub(super) fn agent_running(&self, purpose: &Purpose) -> bool {
        self.agent_job.is_some()
            && self
                .agent_turns
                .last()
                .is_some_and(|turn| &turn.purpose == purpose)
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
            started: std::time::Instant::now(),
            took: None,
            shown: crate::preview::Answer::default(),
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

    fn drive(app: &mut App, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while (app.fix.is_some()
            || app.agent_job.is_some()
            || app.execution.runs.going().next().is_some())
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
